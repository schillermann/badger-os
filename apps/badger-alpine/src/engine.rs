//! Core 3D alpine downhill skiing simulation (`BadgerAlpineSession`) implementing [`ArcadeGame`]
//! and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::course::{
    CourseId, CourseObject, CourseSpawner, ObjectKind, MAX_OBJECTS, OUTER_WALL_Q8,
    PISTE_HALF_WIDTH_Q8,
};
use crate::math::Q8_ONE;
use crate::sound::{AlpineSfx, BadgerAlpineSynth, SoundToggle};

/// Fixed simulation step interval in milliseconds (`40 Hz`).
pub const STEP_INTERVAL_MS: u16 = 25;

const MAX_TICK_DT_MS: u16 = 125;
const INITIAL_LIVES: u8 = 3;
const JUMP_GRAVITY_Q8: i32 = 28;
const HOP_IMPULSE_Q8: i32 = 380;
const RAMP_IMPULSE_Q8: i32 = 660;
const BOULDER_CLEAR_HEIGHT_Q8: i32 = 72;
const CRASH_TICKS: u8 = 26;
const INVULN_TICKS: u8 = 54;

const ACCENT_ICE: Color = Color::rgb(0x38, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x28);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x4C, 0x4C);
const ACCENT_GREEN: Color = Color::rgb(0x4C, 0xF0, 0x84);

/// High-level lifecycle phase of [`BadgerAlpineSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active alpine downhill run toward the finish arch.
    Playing,
    /// Gameplay paused by player (`P` / `Start`).
    Paused,
    /// Skier crossed the alpine finish arch; awaiting next mountain or replay.
    Finished,
    /// Skier wiped out on final life; awaiting restart.
    GameOver,
}

/// Cohesive held-input tracker merging keyboard & Gamepad 0 state.
#[derive(Clone, Copy, Debug)]
struct SkierControls {
    prev_pad: GamepadState,
    steer_dir: i8,
    steer_decay: u8,
    tuck_held: bool,
    brake_held: bool,
    jump_queued: bool,
}

impl SkierControls {
    const fn new() -> Self {
        Self {
            prev_pad: GamepadState::new(0, 0, 0),
            steer_dir: 0,
            steer_decay: 0,
            tuck_held: false,
            brake_held: false,
            jump_queued: false,
        }
    }

    fn clear(&mut self) {
        self.steer_dir = 0;
        self.steer_decay = 0;
        self.tuck_held = false;
        self.brake_held = false;
        self.jump_queued = false;
    }

    fn latch_pad(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.prev_pad;
        self.prev_pad = pad;
        self.steer_dir = match (pad.left(), pad.right()) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        };
        self.steer_decay = 0;
        self.tuck_held = pad.down() || pad.button(1);
        self.brake_held = pad.up();
        if (pad.button(3) && !prev.button(3)) || (pad.button(2) && !prev.button(2)) {
            self.jump_queued = true;
        }
        prev
    }
}

/// Hardware-blind, zero-heap 3D alpine downhill skiing session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerAlpineSession {
    language: LanguageTag,
    course: CourseId,
    phase: GamePhase,
    tick_counter: u32,
    tick_accum_ms: u16,
    last_now_ms: Option<u64>,

    // Skier 3D world pose & velocity (Q8 fixed-point)
    player_z_q8: i32,
    player_x_q8: i32,
    lateral_vel_q8: i32,
    speed_q8: i32,
    jump_y_q8: i32,
    jump_vz_q8: i32,
    lean_q8: i16,
    camera_pitch_q8: i16,
    ice_timer: u8,
    crash_timer: u8,
    invuln_timer: u8,
    skier_trail: [i16; 8],

    // Score, lives, timing, and slalom combo
    lives: u8,
    score: u32,
    high_score: u32,
    elapsed_ms: u32,
    best_time_ms: u32,
    gates_cleared: u16,
    gate_combo: u8,

    // Active 3D slope objects & deterministic spawner
    spawner: CourseSpawner,
    objects: [CourseObject; MAX_OBJECTS],

    controls: SkierControls,
    synth: BadgerAlpineSynth,
}

impl Default for BadgerAlpineSession {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgerAlpineSession {
    /// Creates a fresh English Badger Alpine session on Course 1 (`Badger Ridge`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a fresh Badger Alpine session in `language`.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_course(language, CourseId::BadgerRidge, 0, 0, 0)
    }

    /// Creates a session on a specific [`CourseId`], preserving `score`, `high_score`, and `best_time_ms`.
    #[must_use]
    pub fn with_course(
        language: LanguageTag,
        course: CourseId,
        score: u32,
        high_score: u32,
        best_time_ms: u32,
    ) -> Self {
        let mut session = Self {
            language,
            course,
            phase: GamePhase::Playing,
            tick_counter: 0,
            tick_accum_ms: 0,
            last_now_ms: None,
            player_z_q8: 0,
            player_x_q8: 0,
            lateral_vel_q8: 0,
            speed_q8: course.start_speed_q8(),
            jump_y_q8: 0,
            jump_vz_q8: 0,
            lean_q8: 0,
            camera_pitch_q8: 0,
            ice_timer: 0,
            crash_timer: 0,
            invuln_timer: 0,
            skier_trail: [0; 8],
            lives: INITIAL_LIVES,
            score,
            high_score: high_score.max(score),
            elapsed_ms: 0,
            best_time_ms,
            gates_cleared: 0,
            gate_combo: 0,
            spawner: CourseSpawner::new(course),
            objects: [CourseObject::EMPTY; MAX_OBJECTS],
            controls: SkierControls::new(),
            synth: BadgerAlpineSynth::new(),
        };
        session.spawner.populate(0, &mut session.objects);
        session
    }

    /// Active display language.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Active mountain course.
    #[must_use]
    pub const fn course(&self) -> CourseId {
        self.course
    }

    /// Current game lifecycle phase.
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    /// Current simulation tick counter.
    #[must_use]
    pub const fn tick_counter(&self) -> u32 {
        self.tick_counter
    }

    /// Current downhill distance in `Q8` meters.
    #[must_use]
    pub const fn player_z_q8(&self) -> i32 {
        self.player_z_q8
    }

    /// Current downhill distance in whole meters.
    #[must_use]
    pub const fn distance_m(&self) -> i32 {
        self.player_z_q8 >> 8
    }

    /// Remaining distance to the finish arch in whole meters.
    #[must_use]
    pub const fn remaining_m(&self) -> i32 {
        let rem = self.course.length_m() - self.distance_m();
        if rem > 0 {
            rem
        } else {
            0
        }
    }

    /// Current lateral skier coordinate across the piste (`Q8`).
    #[must_use]
    pub const fn player_x_q8(&self) -> i32 {
        self.player_x_q8
    }

    /// Current downhill speed in `Q8` meters per second.
    #[must_use]
    pub const fn speed_q8(&self) -> i32 {
        self.speed_q8
    }

    /// Current downhill speed converted to km/h (`m/s * 3.6`).
    #[must_use]
    pub const fn speed_kmh(&self) -> u16 {
        let kmh = (self.speed_q8 * 36) / (10 * Q8_ONE);
        if kmh < 0 {
            0
        } else if kmh > 999 {
            999
        } else {
            kmh as u16
        }
    }

    /// Current jump height above the snow surface (`Q8`; `0` = grounded).
    #[must_use]
    pub const fn jump_y_q8(&self) -> i32 {
        self.jump_y_q8
    }

    /// Returns whether the skier is currently airborne.
    #[must_use]
    pub const fn is_airborne(&self) -> bool {
        self.jump_y_q8 > 0
    }

    /// Returns whether the skier is holding aero tuck (Hocke).
    #[must_use]
    pub const fn is_tucking(&self) -> bool {
        self.controls.tuck_held && !self.is_airborne() && self.crash_timer == 0
    }

    /// Current visual carving lean (`-256..=256`).
    #[must_use]
    pub const fn lean_q8(&self) -> i16 {
        self.lean_q8
    }

    /// Smoothed camera hill pitch offset (`Q8` pixels).
    #[must_use]
    pub const fn camera_pitch_q8(&self) -> i16 {
        self.camera_pitch_q8
    }

    /// Remaining crash tumble ticks (`0` = skiing normally).
    #[must_use]
    pub const fn crash_timer(&self) -> u8 {
        self.crash_timer
    }

    /// Remaining post-crash invulnerability ticks.
    #[must_use]
    pub const fn invuln_timer(&self) -> u8 {
        self.invuln_timer
    }

    /// Returns whether the skier is currently gliding on a glazed ice patch.
    #[must_use]
    pub const fn is_on_ice(&self) -> bool {
        self.ice_timer > 0
    }

    /// Recent lateral skier positions for rendering twin ski carve tracks.
    #[must_use]
    pub const fn skier_trail(&self) -> &[i16; 8] {
        &self.skier_trail
    }

    /// Active 3D slope objects ahead of the skier.
    #[must_use]
    pub const fn objects(&self) -> &[CourseObject; MAX_OBJECTS] {
        &self.objects
    }

    /// Remaining skier lives.
    #[must_use]
    pub const fn lives(&self) -> u8 {
        self.lives
    }

    /// Current run score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    /// Highest recorded score in this session.
    #[must_use]
    pub const fn high_score(&self) -> u32 {
        self.high_score
    }

    /// Elapsed run time in milliseconds.
    #[must_use]
    pub const fn elapsed_ms(&self) -> u32 {
        self.elapsed_ms
    }

    /// Best finish time in milliseconds (`0` if not finished yet).
    #[must_use]
    pub const fn best_time_ms(&self) -> u32 {
        self.best_time_ms
    }

    /// Number of slalom gates cleared on this run.
    #[must_use]
    pub const fn gates_cleared(&self) -> u16 {
        self.gates_cleared
    }

    /// Current consecutive slalom gate combo.
    #[must_use]
    pub const fn gate_combo(&self) -> u8 {
        self.gate_combo
    }

    /// Current audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle_state()
    }

    /// Restarts the current course (or advances to the next mountain if finished).
    pub fn restart_or_next_course(&mut self) {
        let toggle = self.synth.toggle_state();
        let next_course = if self.phase == GamePhase::Finished {
            self.course.next()
        } else {
            self.course
        };
        let carried_score = if self.phase == GamePhase::Finished {
            self.score
        } else {
            0
        };
        *self = Self::with_course(
            self.language,
            next_course,
            carried_score,
            self.high_score,
            self.best_time_ms,
        );
        if toggle == SoundToggle::Muted {
            self.synth.toggle_mute();
        }
    }

    /// Injects a single deterministic test object at `(z_m, x_q8)` for unit tests.
    #[cfg(test)]
    pub fn set_single_test_object(&mut self, kind: ObjectKind, z_m: i32, x_q8: i16, half_w: i16) {
        self.objects = [CourseObject::EMPTY; MAX_OBJECTS];
        self.objects[0] = CourseObject {
            kind,
            z_q8: z_m * Q8_ONE,
            x_q8,
            half_w_q8: half_w,
            flags: 0,
        };
    }

    /// Builds the declarative HUD sidebar board for the native compositor.
    #[must_use]
    pub fn hud_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language == LanguageTag::DE;
        let speed_metric = HudMetric::new(
            HudText::from_str_lossy("KM/H"),
            HudText::from_args(format_args!("{:03}", self.speed_kmh())),
            HUD_LABEL,
            if self.is_tucking() {
                ACCENT_GOLD
            } else {
                ACCENT_ICE
            },
        );
        let rem_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "ZIEL M" } else { "GOAL M" }),
            HudText::from_args(format_args!("{:04}", self.remaining_m())),
            HUD_LABEL,
            HUD_VALUE,
        );
        let score_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
            HudText::from_u32_6(self.score),
            HUD_LABEL,
            ACCENT_GOLD,
        )
        .with_dim_leading_zeros();
        let lives_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "LEBEN" } else { "LIVES" }),
            HudText::from_u16_2(u16::from(self.lives)),
            HUD_LABEL,
            if self.lives <= 1 {
                ACCENT_RED
            } else {
                ACCENT_GREEN
            },
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy(self.course.title()),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_ICE,
        )
        .with_metric(speed_metric)
        .with_metric(rem_metric)
        .with_metric(score_metric)
        .with_metric(lives_metric)
    }

    fn add_points(&mut self, pts: u32) {
        self.score = self.score.saturating_add(pts);
        if self.score > self.high_score {
            self.high_score = self.score;
        }
    }

    /// Advances the alpine simulation by one deterministic `25 ms` tick.
    pub fn step_tick(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            self.synth.update_motion(false, 0, 0, false);
            return false;
        }

        self.tick_counter = self.tick_counter.wrapping_add(1);
        self.elapsed_ms = self.elapsed_ms.saturating_add(u32::from(STEP_INTERVAL_MS));

        if self.ice_timer > 0 {
            self.ice_timer -= 1;
        }
        if self.invuln_timer > 0 {
            self.invuln_timer -= 1;
        }

        // Decay keyboard tap steering smoothly when no gamepad is holding a direction.
        if self.controls.steer_decay > 0 {
            self.controls.steer_decay -= 1;
            if self.controls.steer_decay == 0 {
                self.controls.steer_dir = 0;
            }
        }

        // 1. Progressive downhill speed escalation: the closer to the finish, the faster you go!
        let length_m = self.course.length_m().max(1);
        let progress_q8 = (self.player_z_q8 / length_m).clamp(0, Q8_ONE);
        let start_spd = self.course.start_speed_q8();
        let finish_spd = self.course.finish_cruise_speed_q8();
        let mut target_spd = start_spd + (((finish_spd - start_spd) * progress_q8) >> 8);

        if self.crash_timer > 0 {
            self.crash_timer -= 1;
            target_spd = 4 * Q8_ONE;
        } else {
            if self.controls.tuck_held && !self.is_airborne() {
                target_spd += self.course.tuck_bonus_q8();
            } else if self.controls.brake_held && !self.is_airborne() {
                target_spd = (target_spd * 62) / 100;
            }
            if self.ice_timer > 0 {
                target_spd += 4 * Q8_ONE;
            }
            // Carving edges scrub a slight realistic amount of speed on hard turns.
            let carve_drag = (i32::from(self.lean_q8.abs()) * 3) >> 8;
            target_spd -= carve_drag * (Q8_ONE / 4);
            // Deep off-piste powder slows the skier down.
            if self.player_x_q8.abs() > PISTE_HALF_WIDTH_Q8 && !self.is_airborne() {
                target_spd = (target_spd * 72) / 100;
            }
        }

        // Smooth acceleration / deceleration toward target downhill speed.
        let accel = if self.crash_timer > 0 {
            140
        } else if self.speed_q8 < target_spd {
            if self.controls.tuck_held {
                56
            } else {
                34
            }
        } else if self.controls.brake_held {
            72
        } else {
            36
        };
        if self.speed_q8 < target_spd {
            self.speed_q8 = (self.speed_q8 + accel).min(target_spd);
        } else {
            self.speed_q8 = (self.speed_q8 - accel).max(target_spd);
        }

        // 2. Carving & centrifugal curve physics.
        let steer = if self.crash_timer > 0 {
            0
        } else {
            i32::from(self.controls.steer_dir)
        };
        let target_lean = (steer * Q8_ONE) as i16;
        let lean_step = if self.ice_timer > 0 { 22 } else { 44 };
        if self.lean_q8 < target_lean {
            self.lean_q8 = (self.lean_q8 + lean_step).min(target_lean);
        } else if self.lean_q8 > target_lean {
            self.lean_q8 = (self.lean_q8 - lean_step).max(target_lean);
        }

        let grip = if self.is_airborne() {
            14
        } else if self.ice_timer > 0 {
            22
        } else if self.controls.tuck_held {
            42
        } else {
            58
        };
        let target_lat = steer * (12 * Q8_ONE);
        if self.lateral_vel_q8 < target_lat {
            self.lateral_vel_q8 = (self.lateral_vel_q8 + grip * 8).min(target_lat);
        } else if self.lateral_vel_q8 > target_lat {
            self.lateral_vel_q8 = (self.lateral_vel_q8 - grip * 8).max(target_lat);
        }

        // Centrifugal push from mountain curves (scaled by speed so fast curves demand active carving!).
        let curve_pull = self.course.curve_at(self.distance_m());
        let centrifugal = -((curve_pull * (self.speed_q8 >> 8)) >> 4);
        self.player_x_q8 = (self.player_x_q8 + ((self.lateral_vel_q8 + centrifugal) / 40))
            .clamp(-OUTER_WALL_Q8, OUTER_WALL_Q8);

        // 3. Jump & gravity physics.
        if self.controls.jump_queued {
            self.controls.jump_queued = false;
            if !self.is_airborne() && self.crash_timer == 0 {
                self.jump_vz_q8 = HOP_IMPULSE_Q8;
                self.synth.trigger(AlpineSfx::Jump);
            }
        }
        if self.jump_y_q8 > 0 || self.jump_vz_q8 > 0 {
            self.jump_y_q8 += self.jump_vz_q8 / 8;
            self.jump_vz_q8 -= JUMP_GRAVITY_Q8;
            if self.jump_y_q8 <= 0 {
                self.jump_y_q8 = 0;
                self.jump_vz_q8 = 0;
                self.synth.trigger(AlpineSfx::Land);
            }
        }

        // 4. Advance downhill distance (`dt = 1/40 s`).
        let prev_z = self.player_z_q8;
        self.player_z_q8 += self.speed_q8 / 40;

        // Smooth camera hill pitch toward terrain slope ahead.
        let target_pitch = (self.course.hill_pitch_at(self.distance_m() + 24) * Q8_ONE) as i16;
        self.camera_pitch_q8 += (target_pitch - self.camera_pitch_q8) / 8;

        // Record ski carve trail for the snow renderer.
        if (self.tick_counter & 1) == 0 {
            for i in (1..self.skier_trail.len()).rev() {
                self.skier_trail[i] = self.skier_trail[i - 1];
            }
            self.skier_trail[0] = self.player_x_q8 as i16;
        }

        // Award distance points every tick proportional to speed.
        if self.crash_timer == 0 {
            let dist_pts = ((self.speed_q8 >> 8) / 5).max(1) as u32;
            self.add_points(dist_pts);
        }

        // 5. Evaluate collisions & gate/ramp/ice triggers between `prev_z` and `player_z_q8`.
        self.resolve_object_interactions(prev_z);

        // 6. Check finish line crossing!
        if self.player_z_q8 >= length_m * Q8_ONE {
            self.player_z_q8 = length_m * Q8_ONE;
            self.phase = GamePhase::Finished;
            // Time bonus rewards fast aggressive runs!
            let par_ms = (length_m as u32) * 55;
            let time_bonus = par_ms.saturating_sub(self.elapsed_ms) / 5;
            self.add_points(1_500 + time_bonus);
            if self.best_time_ms == 0 || self.elapsed_ms < self.best_time_ms {
                self.best_time_ms = self.elapsed_ms;
            }
            self.synth.trigger(AlpineSfx::Finish);
            self.synth.update_motion(false, 0, 0, false);
            return true;
        }

        // 7. Populate upcoming obstacles ahead of the skier.
        self.spawner.populate(self.player_z_q8, &mut self.objects);

        // 8. Update continuous stereo wind & ski-carve snow hiss.
        let spd_norm = ((self.speed_q8 * 255) / (46 * Q8_ONE)).clamp(0, 255) as u8;
        let carve_norm = self.lean_q8.unsigned_abs().min(255) as u8;
        self.synth
            .update_motion(true, spd_norm, carve_norm, self.is_airborne());

        true
    }

    fn resolve_object_interactions(&mut self, prev_z: i32) {
        let cur_z = self.player_z_q8;
        let px = self.player_x_q8;
        let air_y = self.jump_y_q8;

        for idx in 0..MAX_OBJECTS {
            let obj = self.objects[idx];
            if !obj.is_active() || obj.is_triggered() {
                continue;
            }
            // Trigger band: object crossed the skier's Z plane during this tick.
            if obj.z_q8 < prev_z - (2 * Q8_ONE) || obj.z_q8 > cur_z + (2 * Q8_ONE) {
                continue;
            }
            let dx = (px - i32::from(obj.x_q8)).abs();
            let half_w = i32::from(obj.half_w_q8);

            match obj.kind {
                ObjectKind::SlalomGate => {
                    self.objects[idx].mark_triggered();
                    if dx <= half_w {
                        self.gates_cleared = self.gates_cleared.saturating_add(1);
                        self.gate_combo = self.gate_combo.saturating_add(1).min(9);
                        let pts = 250 + u32::from(self.gate_combo) * 50;
                        self.add_points(pts);
                        self.speed_q8 += 2 * Q8_ONE;
                        self.synth.trigger(AlpineSfx::SlalomGate {
                            combo: self.gate_combo,
                        });
                    } else {
                        self.gate_combo = 0;
                    }
                }
                ObjectKind::JumpRamp => {
                    if dx <= half_w && !self.is_airborne() && self.crash_timer == 0 {
                        self.objects[idx].mark_triggered();
                        self.jump_vz_q8 = RAMP_IMPULSE_Q8;
                        self.jump_y_q8 = 16;
                        self.speed_q8 += 3 * Q8_ONE;
                        self.add_points(200);
                        self.synth.trigger(AlpineSfx::Jump);
                    }
                }
                ObjectKind::IcePatch => {
                    if dx <= half_w && !self.is_airborne() {
                        self.objects[idx].mark_triggered();
                        self.ice_timer = 32;
                        self.speed_q8 += 3 * Q8_ONE;
                        self.synth.trigger(AlpineSfx::IceGlide);
                    }
                }
                ObjectKind::Boulder => {
                    if dx <= half_w && air_y < BOULDER_CLEAR_HEIGHT_Q8 {
                        self.objects[idx].mark_triggered();
                        self.trigger_crash();
                    }
                }
                ObjectKind::PineTree => {
                    if dx <= half_w {
                        self.objects[idx].mark_triggered();
                        self.trigger_crash();
                    }
                }
                ObjectKind::FinishArch | ObjectKind::Empty => {}
            }
        }
    }

    fn trigger_crash(&mut self) {
        if self.invuln_timer > 0 || self.crash_timer > 0 {
            return;
        }
        self.gate_combo = 0;
        self.speed_q8 = (self.speed_q8 / 3).max(4 * Q8_ONE);
        self.lateral_vel_q8 = 0;
        self.jump_y_q8 = 0;
        self.jump_vz_q8 = 0;
        self.crash_timer = CRASH_TICKS;
        self.invuln_timer = INVULN_TICKS;
        self.lives = self.lives.saturating_sub(1);

        if self.lives == 0 {
            self.phase = GamePhase::GameOver;
            self.synth.trigger(AlpineSfx::GameOver);
            self.synth.update_motion(false, 0, 0, false);
        } else {
            self.synth.trigger(AlpineSfx::Crash);
        }
    }
}

impl AudioSource for BadgerAlpineSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerAlpineSession {
    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.controls.clear();
    }
    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::ArrowLeft | AppInput::Char('a') | AppInput::Char('A') => {
                self.controls.steer_dir = -1;
                self.controls.steer_decay = 6;
                true
            }
            AppInput::ArrowRight | AppInput::Char('d') | AppInput::Char('D') => {
                self.controls.steer_dir = 1;
                self.controls.steer_decay = 6;
                true
            }
            AppInput::ArrowDown | AppInput::Char('s') | AppInput::Char('S') => {
                self.controls.tuck_held = true;
                self.controls.brake_held = false;
                true
            }
            AppInput::ArrowUp | AppInput::Char('w') | AppInput::Char('W') => {
                self.controls.brake_held = true;
                self.controls.tuck_held = false;
                true
            }
            AppInput::Char(' ') => {
                if self.phase == GamePhase::Finished || self.phase == GamePhase::GameOver {
                    self.restart_or_next_course();
                } else {
                    self.controls.jump_queued = true;
                }
                true
            }
            AppInput::Enter | AppInput::Char('r') | AppInput::Char('R') => {
                if self.phase == GamePhase::Finished
                    || self.phase == GamePhase::GameOver
                    || matches!(input, AppInput::Char('r' | 'R'))
                {
                    self.restart_or_next_course();
                    true
                } else {
                    false
                }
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
                let r1_edge = pad.button(6) && !prev.button(6);
                let start_edge = pad.button(10) && !prev.button(10);
                let confirm_edge =
                    (pad.button(3) && !prev.button(3)) || (pad.button(2) && !prev.button(2));
                if r1_edge {
                    self.synth.toggle_mute();
                    return true;
                }
                if self.phase == GamePhase::Finished || self.phase == GamePhase::GameOver {
                    if start_edge || confirm_edge {
                        self.restart_or_next_course();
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
