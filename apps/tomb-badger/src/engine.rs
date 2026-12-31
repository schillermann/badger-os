//! Core 3D Tomb Raider 1 inspired temple adventure engine (`TombBadgerSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    MAX_HUD_SIDEBAR_ROWS,
};

use crate::chamber::{
    ChamberId, ChamberSpec, CELL_PIT, CELL_WALL, MAX_GUARDIANS, MAX_LEVERS, MAX_RELICS, STEP_Y_Q8,
};
use crate::math::{cos_q8, sin_q8};
use crate::render::{rebuild_scene, SceneCache};
use crate::sound::{TombBadgerSynth, TombSfx};

/// Fixed simulation tick interval (`33 ms` ≈ 30 FPS — classic Tomb Raider 1 cadence).
pub const STEP_INTERVAL_MS: u16 = 33;
/// Cap on elapsed delta per host tick so suspend/resume never leaps across chasms.
const MAX_TICK_DT_MS: u16 = 100;

/// Player collision half-radius in Q8 world units (`~0.28` blocks).
const PLAYER_RADIUS_Q8: i32 = 72;
/// Forward run speed per tick in Q8 units (`~3.1` blocks/sec at 30 Hz).
const RUN_SPEED_Q8: i32 = 26;
/// Backward step speed per tick in Q8 units.
const BACK_SPEED_Q8: i32 = 16;
/// Strafe speed per tick in Q8 units.
const STRAFE_SPEED_Q8: i32 = 20;
/// Turn rate per tick (`4 / 256` circle ≈ `5.6°` per tick → full 360° in ~2.1s).
const TURN_STEP: u8 = 4;

/// Initial upward jump velocity in Q8 units/tick.
const JUMP_IMPULSE_Q8: i32 = 34;
/// Gravity deceleration per tick in Q8 units/tick².
const GRAVITY_Q8: i32 = 4;
/// Maximum step-up height without jumping (`0.5` block = 1 elevation unit).
const AUTO_STEP_Q8: i32 = STEP_Y_Q8;
/// Maximum ledge height the Badger can grab & hoist onto while jumping (`1.25` blocks).
const LEDGE_GRAB_MAX_Q8: i32 = 320;

const MAX_HEALTH: u8 = 5;
const INVULN_TICKS: u8 = 36;
const SPARK_COOLDOWN_TICKS: u8 = 16;
const SPARK_SPEED_Q8: i32 = 54;
const SPARK_LIFETIME_TICKS: u8 = 28;

const HUD_LABEL: Color = Color::rgb(0x9E, 0xAC, 0xC4);
const HUD_VALUE: Color = Color::rgb(0xF4, 0xF6, 0xFA);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xCC, 0x38);
const ACCENT_TEAL: Color = Color::rgb(0x38, 0xD8, 0xC8);
const ACCENT_GREEN: Color = Color::rgb(0x46, 0xE8, 0x86);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x48, 0x48);

/// High-level lifecycle phase of a Tomb Badger session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active 3D temple exploration and platforming.
    Playing,
    /// Paused by player.
    Paused,
    /// Entered the unlocked exit portal — ready to advance to the next chamber.
    ChamberClear,
    /// All health lost — ready to restart the current chamber.
    GameOver,
}

#[derive(Clone, Copy, Debug, Default)]
struct ControlLatch {
    turn_dir: i8,
    turn_decay: u8,
    move_dir: i8,
    move_decay: u8,
    strafe_dir: i8,
    strafe_decay: u8,
    jump_queued: bool,
    action_queued: bool,
    pad: GamepadState,
    pad_active: bool,
}

impl ControlLatch {
    const fn new() -> Self {
        Self {
            turn_dir: 0,
            turn_decay: 0,
            move_dir: 0,
            move_decay: 0,
            strafe_dir: 0,
            strafe_decay: 0,
            jump_queued: false,
            action_queued: false,
            pad: GamepadState::new(0, 0, 0),
            pad_active: false,
        }
    }

    fn clear(&mut self) {
        self.turn_dir = 0;
        self.turn_decay = 0;
        self.move_dir = 0;
        self.move_decay = 0;
        self.strafe_dir = 0;
        self.strafe_decay = 0;
        self.jump_queued = false;
        self.action_queued = false;
    }

    fn latch_pad(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.pad;
        self.pad = pad;
        self.pad_active = true;
        // Button 2 (A/Cross) = Jump; Button 3 (B/Circle) or Button 1 (X/Square) = Action/Spark.
        if pad.button(2) && !prev.button(2) {
            self.jump_queued = true;
        }
        if (pad.button(3) && !prev.button(3)) || (pad.button(1) && !prev.button(1)) {
            self.action_queued = true;
        }
        prev
    }

    fn sample_axes(&mut self) -> (i8, i8, i8) {
        let mut turn = 0i8;
        let mut fwd = 0i8;
        let mut strafe = 0i8;

        if self.pad_active {
            if self.pad.left() {
                turn = -1;
            } else if self.pad.right() {
                turn = 1;
            }
            if self.pad.up() {
                fwd = 1;
            } else if self.pad.down() {
                fwd = -1;
            }
            // L1 (button 4) / R1 (button 5) strafe sidestep.
            if self.pad.button(4) {
                strafe = -1;
            } else if self.pad.button(5) {
                strafe = 1;
            }
        }

        if turn == 0 && self.turn_decay > 0 {
            turn = self.turn_dir;
            self.turn_decay -= 1;
            if self.turn_decay == 0 {
                self.turn_dir = 0;
            }
        }
        if fwd == 0 && self.move_decay > 0 {
            fwd = self.move_dir;
            self.move_decay -= 1;
            if self.move_decay == 0 {
                self.move_dir = 0;
            }
        }
        if strafe == 0 && self.strafe_decay > 0 {
            strafe = self.strafe_dir;
            self.strafe_decay -= 1;
            if self.strafe_decay == 0 {
                self.strafe_dir = 0;
            }
        }
        (turn, fwd, strafe)
    }
}

/// Live patrolling Stone Scarab guardian runtime state.
#[derive(Clone, Copy, Debug)]
struct GuardianState {
    alive: bool,
    x_q8: i32,
    y_q8: i32,
    z_q8: i32,
    yaw: u8,
    phase: u8,
}

impl GuardianState {
    const DEAD: Self = Self {
        alive: false,
        x_q8: 0,
        y_q8: 0,
        z_q8: 0,
        yaw: 0,
        phase: 0,
    };
}

/// Live Relic Spark bolt fired by the Badger adventurer.
#[derive(Clone, Copy, Debug)]
struct SparkBolt {
    active: bool,
    x_q8: i32,
    y_q8: i32,
    z_q8: i32,
    vx_q8: i32,
    vz_q8: i32,
    ttl: u8,
}

impl SparkBolt {
    const IDLE: Self = Self {
        active: false,
        x_q8: 0,
        y_q8: 0,
        z_q8: 0,
        vx_q8: 0,
        vz_q8: 0,
        ttl: 0,
    };
}

/// Hardware-blind, zero-heap 3D Tomb Badger gameplay session (`<= 4096` bytes).
#[derive(Clone, Copy, Debug)]
pub struct TombBadgerSession {
    language: LanguageTag,
    chamber: ChamberId,
    phase: GamePhase,
    tick: u32,
    score: u32,
    health: u8,
    invuln_timer: u8,

    // Player 3D transform & physics in Q8 world units.
    player_x: i32,
    player_y: i32,
    player_z: i32,
    player_vy: i16,
    player_yaw: u8,
    grounded: bool,
    moving: bool,
    run_phase: u8,
    step_sound_cd: u8,

    // Last safe tile coordinates for pit-fall respawn.
    safe_x: i32,
    safe_y: i32,
    safe_z: i32,

    // Chamber interaction state.
    lever_mask: u8,
    relic_mask: u8,
    gate_open_progress: u8, // 0 = closed, 80 = fully raised
    spark_cooldown: u8,
    spark: SparkBolt,
    guardians: [GuardianState; MAX_GUARDIANS],

    // Input, clock, audio, and cached 3D screen-space triangles.
    controls: ControlLatch,
    last_now_ms: Option<u64>,
    tick_accum_ms: u16,
    synth: TombBadgerSynth,
    scene: SceneCache,
}

impl TombBadgerSession {
    /// Creates a new English session starting in [`ChamberId::SunkenAtrium`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a new localized session starting in [`ChamberId::SunkenAtrium`].
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_chamber(language, ChamberId::SunkenAtrium, 0)
    }

    /// Creates a session initialized to a specific `chamber` and carried `score`.
    #[must_use]
    pub fn with_chamber(language: LanguageTag, chamber: ChamberId, score: u32) -> Self {
        let spec = chamber.spec();
        let (sx, sz) = ChamberSpec::cell_center_xz(spec.spawn.0, spec.spawn.1);
        let sy = spec
            .floor_y_q8(spec.spawn.0 as i32, spec.spawn.1 as i32)
            .unwrap_or(STEP_Y_Q8);

        let mut guardians = [GuardianState::DEAD; MAX_GUARDIANS];
        let gcount = (spec.guardian_count as usize).min(MAX_GUARDIANS);
        for (i, slot) in guardians.iter_mut().enumerate().take(gcount) {
            let sp = spec.guardians[i];
            if sp.is_active() {
                let (gx, gz) = ChamberSpec::cell_center_xz(sp.gx, sp.gz);
                let gy = spec
                    .floor_y_q8(sp.gx as i32, sp.gz as i32)
                    .unwrap_or(STEP_Y_Q8);
                *slot = GuardianState {
                    alive: true,
                    x_q8: gx,
                    y_q8: gy,
                    z_q8: gz,
                    yaw: 64,
                    phase: (i as u8) * 96,
                };
            }
        }

        let mut session = Self {
            language,
            chamber,
            phase: GamePhase::Playing,
            tick: 0,
            score,
            health: MAX_HEALTH,
            invuln_timer: 0,
            player_x: sx,
            player_y: sy,
            player_z: sz,
            player_vy: 0,
            player_yaw: spec.spawn_yaw,
            grounded: true,
            moving: false,
            run_phase: 0,
            step_sound_cd: 0,
            safe_x: sx,
            safe_y: sy,
            safe_z: sz,
            lever_mask: 0,
            relic_mask: 0,
            gate_open_progress: 0,
            spark_cooldown: 0,
            spark: SparkBolt::IDLE,
            guardians,
            controls: ControlLatch::new(),
            last_now_ms: None,
            tick_accum_ms: 0,
            synth: TombBadgerSynth::new(),
            scene: SceneCache::empty(),
        };
        session.rebuild_scene_cache();
        session
    }

    /// Rebuilds the cached projected 3D triangle list for the current frame.
    pub fn rebuild_scene_cache(&mut self) {
        let mut next = SceneCache::empty();
        rebuild_scene(self, &mut next);
        self.scene = next;
    }

    #[inline]
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    #[inline]
    #[must_use]
    pub const fn chamber(&self) -> ChamberId {
        self.chamber
    }

    #[inline]
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    #[inline]
    #[must_use]
    pub const fn tick(&self) -> u32 {
        self.tick
    }

    #[inline]
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    #[inline]
    #[must_use]
    pub const fn health(&self) -> u8 {
        self.health
    }

    #[inline]
    #[must_use]
    pub const fn invuln_timer(&self) -> u8 {
        self.invuln_timer
    }

    #[inline]
    #[must_use]
    pub const fn player_x_q8(&self) -> i32 {
        self.player_x
    }

    #[inline]
    #[must_use]
    pub const fn player_y_q8(&self) -> i32 {
        self.player_y
    }

    #[inline]
    #[must_use]
    pub const fn player_z_q8(&self) -> i32 {
        self.player_z
    }

    #[inline]
    #[must_use]
    pub const fn player_yaw(&self) -> u8 {
        self.player_yaw
    }

    #[inline]
    #[must_use]
    pub const fn is_grounded(&self) -> bool {
        self.grounded
    }

    #[inline]
    #[must_use]
    pub const fn is_moving(&self) -> bool {
        self.moving
    }

    #[inline]
    #[must_use]
    pub const fn run_phase(&self) -> u8 {
        self.run_phase
    }

    #[inline]
    #[must_use]
    pub const fn gate_open_progress(&self) -> u8 {
        self.gate_open_progress
    }

    #[inline]
    #[must_use]
    pub const fn is_lever_pulled(&self, idx: usize) -> bool {
        idx < MAX_LEVERS && (self.lever_mask & (1u8 << idx)) != 0
    }

    #[inline]
    #[must_use]
    pub const fn is_relic_collected(&self, idx: usize) -> bool {
        idx < MAX_RELICS && (self.relic_mask & (1u8 << idx)) != 0
    }

    #[inline]
    #[must_use]
    pub const fn relics_collected(&self) -> u8 {
        self.relic_mask.count_ones() as u8
    }

    #[inline]
    #[must_use]
    pub const fn is_gate_open(&self) -> bool {
        let needed = (1u8 << self.chamber.spec().lever_count) - 1;
        (self.lever_mask & needed) == needed
    }

    #[inline]
    #[must_use]
    pub const fn scene_cache(&self) -> &SceneCache {
        &self.scene
    }

    /// Returns `(x, y, z, yaw)` for guardian `idx` if alive.
    #[inline]
    #[must_use]
    pub const fn guardian_pose(&self, idx: usize) -> Option<(i32, i32, i32, u8)> {
        if idx >= MAX_GUARDIANS || !self.guardians[idx].alive {
            return None;
        }
        let g = self.guardians[idx];
        Some((g.x_q8, g.y_q8, g.z_q8, g.yaw))
    }

    /// Returns active Relic Spark bolt `(x, y, z)` if airborne.
    #[inline]
    #[must_use]
    pub const fn spark_pos(&self) -> Option<(i32, i32, i32)> {
        if self.spark.active {
            Some((self.spark.x_q8, self.spark.y_q8, self.spark.z_q8))
        } else {
            None
        }
    }

    /// Positions the adventurer directly (for deterministic tests and preview screenshots).
    pub fn set_player_pose(&mut self, x_q8: i32, y_q8: i32, z_q8: i32, yaw: u8) {
        self.player_x = x_q8;
        self.player_y = y_q8;
        self.player_z = z_q8;
        self.player_yaw = yaw;
        self.rebuild_scene_cache();
    }

    /// Builds the localized HUD sidebar for Arcade Badger.
    #[must_use]
    pub fn hud_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language == LanguageTag::DE;
        let spec = self.chamber.spec();

        let hp_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "LEBEN" } else { "HEALTH" }),
            HudText::from_args(format_args!("{}/{}", self.health, MAX_HEALTH)),
            HUD_LABEL,
            if self.health <= 1 {
                ACCENT_RED
            } else {
                ACCENT_GREEN
            },
        );
        let relic_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "RELIKTE" } else { "RELICS" }),
            HudText::from_args(format_args!(
                "{}/{}",
                self.relics_collected(),
                spec.relic_count
            )),
            HUD_LABEL,
            ACCENT_GOLD,
        );
        let gate_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "TOR" } else { "GATE" }),
            HudText::from_str_lossy(if self.is_gate_open() {
                if is_de {
                    "OFFEN"
                } else {
                    "OPEN"
                }
            } else if is_de {
                "ZU"
            } else {
                "LOCKED"
            }),
            HUD_LABEL,
            if self.is_gate_open() {
                ACCENT_GREEN
            } else {
                ACCENT_RED
            },
        );
        let score_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
            HudText::from_u32_6(self.score),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy(self.chamber.label()),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_TEAL,
        )
        .with_metric(hp_metric)
        .with_metric(relic_metric)
        .with_metric(gate_metric)
        .with_metric(score_metric)
    }

    /// Advances the simulation by one deterministic `33 ms` tick.
    pub fn step_tick(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            self.synth.set_ambience(false);
            return false;
        }
        self.synth.set_ambience(true);
        self.tick = self.tick.wrapping_add(1);
        self.invuln_timer = self.invuln_timer.saturating_sub(1);
        self.spark_cooldown = self.spark_cooldown.saturating_sub(1);
        self.step_sound_cd = self.step_sound_cd.saturating_sub(1);

        let (turn, fwd, strafe) = self.controls.sample_axes();
        if turn < 0 {
            self.player_yaw = self.player_yaw.wrapping_sub(TURN_STEP);
        } else if turn > 0 {
            self.player_yaw = self.player_yaw.wrapping_add(TURN_STEP);
        }

        // Compute horizontal desired displacement along facing + strafe vectors.
        let sin_y = sin_q8(self.player_yaw);
        let cos_y = cos_q8(self.player_yaw);
        let speed = if fwd > 0 {
            RUN_SPEED_Q8
        } else if fwd < 0 {
            -BACK_SPEED_Q8
        } else {
            0
        };
        let mut dx = (sin_y * speed) >> 8;
        let mut dz = (cos_y * speed) >> 8;
        if strafe != 0 {
            let ss = i32::from(strafe) * STRAFE_SPEED_Q8;
            // Right vector is `(cos_y, 0, -sin_y)`.
            dx += (cos_y * ss) >> 8;
            dz += (-sin_y * ss) >> 8;
        }

        self.moving = dx != 0 || dz != 0;
        if self.moving {
            self.run_phase = self.run_phase.wrapping_add(1);
            if self.grounded && self.step_sound_cd == 0 {
                self.synth.trigger(TombSfx::Footstep);
                self.step_sound_cd = 10;
            }
        }

        // Handle queued jump.
        if self.controls.jump_queued {
            self.controls.jump_queued = false;
            if self.grounded {
                self.player_vy = JUMP_IMPULSE_Q8 as i16;
                self.grounded = false;
                self.synth.trigger(TombSfx::Jump);
            }
        }

        // Handle queued Action (pull nearby lever, otherwise fire Relic Spark!).
        if self.controls.action_queued {
            self.controls.action_queued = false;
            if !self.try_pull_nearby_lever() {
                self.try_fire_spark();
            }
        }

        // Apply horizontal movement with axis-separated wall & ledge collision + TR1 ledge-grab!
        self.move_horizontal(dx, dz);

        // Apply vertical gravity & floor landing / pit fall.
        self.step_vertical();

        // Update chamber gate animation, relic pickups, guardians, and Relic Spark bolt.
        self.step_interactions();
        self.step_guardians();
        self.step_spark();

        self.rebuild_scene_cache();
        true
    }

    fn move_horizontal(&mut self, dx: i32, dz: i32) {
        let spec = self.chamber.spec();
        if dx != 0 {
            let nx = self.player_x + dx;
            if self.can_occupy_xz(spec, nx, self.player_z) {
                self.player_x = nx;
            } else {
                self.try_ledge_grab(spec, nx, self.player_z);
            }
        }
        if dz != 0 {
            let nz = self.player_z + dz;
            if self.can_occupy_xz(spec, self.player_x, nz) {
                self.player_z = nz;
            } else {
                self.try_ledge_grab(spec, self.player_x, nz);
            }
        }
    }

    fn can_occupy_xz(&self, spec: &ChamberSpec, x: i32, z: i32) -> bool {
        let gate = spec.gate;
        let gate_closed = self.gate_open_progress < 40;
        for (ox, oz) in [
            (-PLAYER_RADIUS_Q8, -PLAYER_RADIUS_Q8),
            (PLAYER_RADIUS_Q8, -PLAYER_RADIUS_Q8),
            (PLAYER_RADIUS_Q8, PLAYER_RADIUS_Q8),
            (-PLAYER_RADIUS_Q8, PLAYER_RADIUS_Q8),
        ] {
            let gx = (x + ox) >> 8;
            let gz = (z + oz) >> 8;
            let cell = spec.cell(gx, gz);
            if cell >= CELL_WALL {
                return false;
            }
            if gate_closed && gx == gate.0 as i32 && gz == gate.1 as i32 {
                return false;
            }
            if let Some(fy) = spec.floor_y_q8(gx, gz) {
                if fy > self.player_y + AUTO_STEP_Q8 {
                    return false;
                }
            }
        }
        true
    }

    /// Classic Tomb Raider 1 ledge-grab: when airborne and moving into a reachable higher ledge,
    /// hoist smoothly onto the top of the stone block!
    fn try_ledge_grab(&mut self, spec: &ChamberSpec, nx: i32, nz: i32) {
        if self.grounded {
            return;
        }
        let gx = nx >> 8;
        let gz = nz >> 8;
        let Some(target_y) = spec.floor_y_q8(gx, gz) else {
            return;
        };
        if target_y > self.player_y && target_y <= self.player_y + LEDGE_GRAB_MAX_Q8 {
            self.player_x = nx;
            self.player_z = nz;
            self.player_y = target_y;
            self.player_vy = 0;
            self.grounded = true;
            self.safe_x = nx;
            self.safe_y = target_y;
            self.safe_z = nz;
            self.synth.trigger(TombSfx::LedgeGrab);
        }
    }

    fn step_vertical(&mut self) {
        let spec = self.chamber.spec();
        let gx = self.player_x >> 8;
        let gz = self.player_z >> 8;
        let floor_opt = spec.floor_y_q8(gx, gz);

        if self.grounded {
            match floor_opt {
                Some(fy) if fy <= self.player_y + AUTO_STEP_Q8 => {
                    if fy < self.player_y - 16 {
                        // Walked off a ledge -> begin falling.
                        self.grounded = false;
                        self.player_vy = 0;
                    } else {
                        self.player_y = fy;
                        self.safe_x = self.player_x;
                        self.safe_y = fy;
                        self.safe_z = self.player_z;
                    }
                }
                _ => {
                    self.grounded = false;
                    self.player_vy = 0;
                }
            }
        } else {
            self.player_y += i32::from(self.player_vy);
            self.player_vy = (i32::from(self.player_vy) - GRAVITY_Q8).max(-48) as i16;

            if let Some(fy) = floor_opt {
                if self.player_y <= fy && self.player_vy <= 0 {
                    self.player_y = fy;
                    self.player_vy = 0;
                    self.grounded = true;
                    self.safe_x = self.player_x;
                    self.safe_y = fy;
                    self.safe_z = self.player_z;
                    self.synth.trigger(TombSfx::Footstep);
                }
            } else if spec.cell(gx, gz) == CELL_PIT && self.player_y < -64 {
                // Fell into the temple chasm/lava pit -> lose 1 health and respawn on last safe tile.
                self.apply_damage(1);
                if self.phase == GamePhase::Playing {
                    self.player_x = self.safe_x;
                    self.player_y = self.safe_y;
                    self.player_z = self.safe_z;
                    self.player_vy = 0;
                    self.grounded = true;
                }
            }
        }
    }

    fn try_pull_nearby_lever(&mut self) -> bool {
        let spec = self.chamber.spec();
        let count = (spec.lever_count as usize).min(MAX_LEVERS);
        let was_open = self.is_gate_open();
        for (idx, &(gx, gz)) in spec.levers.iter().enumerate().take(count) {
            if self.is_lever_pulled(idx) {
                continue;
            }
            let (lx, lz) = ChamberSpec::cell_center_xz(gx, gz);
            if (self.player_x - lx).abs() <= 210 && (self.player_z - lz).abs() <= 210 {
                self.lever_mask |= 1u8 << idx;
                self.score = self.score.saturating_add(250);
                self.synth.trigger(TombSfx::LeverPull);
                if !was_open && self.is_gate_open() {
                    self.synth.trigger(TombSfx::GateOpen);
                }
                return true;
            }
        }
        false
    }

    fn try_fire_spark(&mut self) {
        if self.spark.active || self.spark_cooldown > 0 {
            return;
        }
        let sin_y = sin_q8(self.player_yaw);
        let cos_y = cos_q8(self.player_yaw);
        self.spark = SparkBolt {
            active: true,
            x_q8: self.player_x + ((sin_y * 64) >> 8),
            y_q8: self.player_y + 84,
            z_q8: self.player_z + ((cos_y * 64) >> 8),
            vx_q8: (sin_y * SPARK_SPEED_Q8) >> 8,
            vz_q8: (cos_y * SPARK_SPEED_Q8) >> 8,
            ttl: SPARK_LIFETIME_TICKS,
        };
        self.spark_cooldown = SPARK_COOLDOWN_TICKS;
        self.synth.trigger(TombSfx::SparkShoot);
    }

    fn step_interactions(&mut self) {
        let spec = self.chamber.spec();

        // Smoothly raise the stone exit gate once all chamber levers are pulled.
        if self.is_gate_open() && self.gate_open_progress < 80 {
            self.gate_open_progress = self.gate_open_progress.saturating_add(2).min(80);
        }

        // Auto-collect nearby Golden Relics.
        let rcount = (spec.relic_count as usize).min(MAX_RELICS);
        for (idx, &(gx, gz)) in spec.relics.iter().enumerate().take(rcount) {
            if self.is_relic_collected(idx) {
                continue;
            }
            let (rx, rz) = ChamberSpec::cell_center_xz(gx, gz);
            if (self.player_x - rx).abs() <= 130 && (self.player_z - rz).abs() <= 130 {
                self.relic_mask |= 1u8 << idx;
                self.score = self.score.saturating_add(500);
                self.synth.trigger(TombSfx::RelicPickup);
            }
        }

        // Check if the player walked through the unlocked Exit Gate!
        if self.is_gate_open() && self.gate_open_progress >= 40 {
            let (gx, gz) = spec.gate;
            let (ex, ez) = ChamberSpec::cell_center_xz(gx, gz);
            if (self.player_x - ex).abs() <= 120 && (self.player_z - ez).abs() <= 120 {
                self.score = self.score.saturating_add(1_000);
                self.phase = GamePhase::ChamberClear;
                self.synth.trigger(TombSfx::ChamberClear);
            }
        }
    }

    fn step_guardians(&mut self) {
        let spec = self.chamber.spec();
        let gcount = (spec.guardian_count as usize).min(MAX_GUARDIANS);
        for idx in 0..gcount {
            if !self.guardians[idx].alive {
                continue;
            }
            let sp = spec.guardians[idx];
            let (cx, cz) = ChamberSpec::cell_center_xz(sp.gx, sp.gz);
            self.guardians[idx].phase = self.guardians[idx].phase.wrapping_add(3);
            let s = sin_q8(self.guardians[idx].phase);
            let nx = cx + ((i32::from(sp.span_x_q8) * s) >> 8);
            let nz = cz + ((i32::from(sp.span_z_q8) * s) >> 8);
            let dx = nx - self.guardians[idx].x_q8;
            self.guardians[idx].x_q8 = nx;
            self.guardians[idx].z_q8 = nz;
            self.guardians[idx].yaw = if dx >= 0 { 64 } else { 192 };

            // Check contact damage with player.
            if (self.player_x - nx).abs() < 96
                && (self.player_z - nz).abs() < 96
                && (self.player_y - self.guardians[idx].y_q8).abs() < 96
            {
                self.apply_damage(1);
            }
        }
    }

    fn step_spark(&mut self) {
        if !self.spark.active {
            return;
        }
        self.spark.x_q8 += self.spark.vx_q8;
        self.spark.z_q8 += self.spark.vz_q8;
        self.spark.ttl = self.spark.ttl.saturating_sub(1);

        let spec = self.chamber.spec();
        if self.spark.ttl == 0 || spec.cell(self.spark.x_q8 >> 8, self.spark.z_q8 >> 8) >= CELL_WALL
        {
            self.spark.active = false;
            return;
        }

        for idx in 0..MAX_GUARDIANS {
            if !self.guardians[idx].alive {
                continue;
            }
            if (self.spark.x_q8 - self.guardians[idx].x_q8).abs() < 110
                && (self.spark.z_q8 - self.guardians[idx].z_q8).abs() < 110
            {
                self.guardians[idx].alive = false;
                self.spark.active = false;
                self.score = self.score.saturating_add(400);
                self.synth.trigger(TombSfx::GuardianHit);
                break;
            }
        }
    }

    fn apply_damage(&mut self, amount: u8) {
        if self.invuln_timer > 0 || self.phase != GamePhase::Playing {
            return;
        }
        self.health = self.health.saturating_sub(amount);
        self.invuln_timer = INVULN_TICKS;
        if self.health == 0 {
            self.phase = GamePhase::GameOver;
            self.synth.trigger(TombSfx::GameOver);
        } else {
            self.synth.trigger(TombSfx::Hurt);
        }
    }

    fn restart_or_next_chamber(&mut self) {
        let next_chamber = if self.phase == GamePhase::ChamberClear {
            self.chamber.next()
        } else {
            self.chamber
        };
        let carried_score = if self.phase == GamePhase::ChamberClear {
            self.score
        } else {
            0
        };
        *self = Self::with_chamber(self.language, next_chamber, carried_score);
    }
}

impl Default for TombBadgerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for TombBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for TombBadgerSession {
    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.controls.clear();
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::ArrowLeft | AppInput::Char('a') | AppInput::Char('A') => {
                self.controls.turn_dir = -1;
                self.controls.turn_decay = 6;
                true
            }
            AppInput::ArrowRight | AppInput::Char('d') | AppInput::Char('D') => {
                self.controls.turn_dir = 1;
                self.controls.turn_decay = 6;
                true
            }
            AppInput::ArrowUp | AppInput::Char('w') | AppInput::Char('W') => {
                self.controls.move_dir = 1;
                self.controls.move_decay = 6;
                true
            }
            AppInput::ArrowDown | AppInput::Char('s') | AppInput::Char('S') => {
                self.controls.move_dir = -1;
                self.controls.move_decay = 6;
                true
            }
            AppInput::Char('q') | AppInput::Char('Q') => {
                self.controls.strafe_dir = -1;
                self.controls.strafe_decay = 6;
                true
            }
            AppInput::Char('e') | AppInput::Char('E') => {
                self.controls.strafe_dir = 1;
                self.controls.strafe_decay = 6;
                true
            }
            AppInput::Char(' ') => {
                if self.phase == GamePhase::ChamberClear || self.phase == GamePhase::GameOver {
                    self.restart_or_next_chamber();
                } else {
                    self.controls.jump_queued = true;
                }
                true
            }
            AppInput::Enter | AppInput::Char('f') | AppInput::Char('F') | AppInput::Char('z') => {
                if self.phase == GamePhase::ChamberClear || self.phase == GamePhase::GameOver {
                    self.restart_or_next_chamber();
                } else {
                    self.controls.action_queued = true;
                }
                true
            }
            AppInput::Char('r') | AppInput::Char('R') => {
                self.restart_or_next_chamber();
                true
            }
            AppInput::Char('p') | AppInput::Char('P') => {
                self.phase = match self.phase {
                    GamePhase::Playing => GamePhase::Paused,
                    GamePhase::Paused => GamePhase::Playing,
                    other => other,
                };
                self.controls.clear();
                true
            }
            AppInput::Char('m') | AppInput::Char('M') => {
                self.synth.toggle_mute();
                true
            }
            AppInput::Gamepad(pad) if pad.pad_id() == 0 => {
                let prev = self.controls.latch_pad(pad);
                let start_edge = pad.button(10) && !prev.button(10);
                let confirm_edge =
                    (pad.button(2) && !prev.button(2)) || (pad.button(3) && !prev.button(3));
                let mute_edge = pad.button(6) && !prev.button(6);
                if mute_edge {
                    self.synth.toggle_mute();
                    return true;
                }
                if self.phase == GamePhase::ChamberClear || self.phase == GamePhase::GameOver {
                    if start_edge || confirm_edge {
                        self.restart_or_next_chamber();
                        return true;
                    }
                    return false;
                }
                if start_edge {
                    self.phase = match self.phase {
                        GamePhase::Playing => GamePhase::Paused,
                        GamePhase::Paused => GamePhase::Playing,
                        other => other,
                    };
                    return true;
                }
                true
            }
            _ => false,
        }
    }

    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_now_ms else {
            self.last_now_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        let dt_ms = now_ms.saturating_sub(prev).min(u64::from(MAX_TICK_DT_MS)) as u16;
        self.last_now_ms = Some(now_ms);
        self.tick_accum_ms = self.tick_accum_ms.saturating_add(dt_ms);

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
}
