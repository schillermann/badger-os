//! Core Super-Scaler 3D coastal sunset racing simulation (`BadgerSunsetSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap,
//! zero-float).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::math::{Rng32, Q8_ONE};
use crate::sound::{BadgerSunsetSynth, RadioStation, SoundToggle, SunsetSfx};
use crate::stage::{
    lane_center_q8, stage_end_z_q8, CarKind, PropKind, RoadProp, StageNode, TrafficCar,
    DRAW_DISTANCE_M, FORK_ZONE_M, MAX_PROPS, MAX_TRAFFIC, OUTER_SHOULDER_Q8, ROAD_HALF_WIDTH_Q8,
    STAGE_LENGTH_M,
};

/// Fixed simulation step interval in milliseconds (`40 Hz`).
pub const STEP_INTERVAL_MS: u16 = 25;

const MAX_TICK_DT_MS: u16 = 125;
/// Starting countdown timer in tenths of a second (`65.0 s`).
const INITIAL_TIMER_TENTHS: u16 = 650;
/// Maximum top speed in LOW gear (`Q8` m/s -> ~175 km/h).
const MAX_SPEED_LOW_Q8: i32 = 12_444;
/// Maximum top speed in HIGH gear (`Q8` m/s -> ~295 km/h).
const MAX_SPEED_HIGH_Q8: i32 = 20_978;
/// Off-road top speed cap (`Q8` m/s -> ~115 km/h).
const MAX_SPEED_OFFROAD_Q8: i32 = 8_180;
/// Crash spinout duration in simulation ticks (`~0.85 s`).
const CRASH_TICKS: u8 = 34;
/// Post-crash invulnerability window in ticks (`~1.2 s`).
const INVULN_TICKS: u8 = 48;
/// Visual checkpoint / radio banner duration in ticks (`~2.0 s`).
const BANNER_TICKS: u8 = 80;

const ACCENT_SUNSET: Color = Color::rgb(0xFF, 0x9C, 0x38);
const ACCENT_CYAN: Color = Color::rgb(0x38, 0xE8, 0xFF);
const ACCENT_PINK: Color = Color::rgb(0xFF, 0x42, 0x8E);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x3A);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x44, 0x48);
const ACCENT_GREEN: Color = Color::rgb(0x4C, 0xF0, 0x88);

/// High-level lifecycle phase of [`BadgerSunsetSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active highway cruise toward the next checkpoint or Tier-5 Goal arch.
    Playing,
    /// Gameplay paused by player (`P` / `Start`).
    Paused,
    /// Player crossed a Tier-5 Goal arch (`A..E`)!
    Finished,
    /// Countdown timer hit zero (`TIME UP`).
    GameOver,
}

/// Cohesive held-input tracker merging discrete keyboard events and continuous Gamepad 0 state.
#[derive(Clone, Copy, Debug)]
struct DriverControls {
    prev_pad: GamepadState,
    steer_dir: i8,
    steer_decay: u8,
    gas_boost: u8,
    brake_decay: u8,
    pad_active: bool,
    pad_gas: bool,
    pad_brake: bool,
}

impl DriverControls {
    const fn new() -> Self {
        Self {
            prev_pad: GamepadState::new(0, 0, 0),
            steer_dir: 0,
            steer_decay: 0,
            gas_boost: 0,
            brake_decay: 0,
            pad_active: false,
            pad_gas: false,
            pad_brake: false,
        }
    }

    fn clear(&mut self) {
        self.steer_dir = 0;
        self.steer_decay = 0;
        self.gas_boost = 0;
        self.brake_decay = 0;
        self.pad_gas = false;
        self.pad_brake = false;
    }

    fn latch_pad(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.prev_pad;
        self.prev_pad = pad;
        self.pad_active = true;
        self.steer_dir = match (pad.left(), pad.right()) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        };
        self.steer_decay = 0;
        self.pad_gas = pad.up() || pad.button(3);
        self.pad_brake = pad.down() || pad.button(1);
        prev
    }

    const fn is_braking(&self) -> bool {
        self.brake_decay > 0 || self.pad_brake
    }

    const fn is_gas_pressed(&self) -> bool {
        self.gas_boost > 0 || self.pad_gas
    }
}

/// Hardware-blind, zero-heap Super-Scaler 3D coastal sunset racing session implementing
/// [`ArcadeGame`] and [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerSunsetSession {
    language: LanguageTag,
    stage: StageNode,
    phase: GamePhase,
    tick_counter: u32,
    tick_accum_ms: u16,
    last_now_ms: Option<u64>,

    // Roadster 3D world pose & kinematics (Q8 fixed-point)
    player_z_q8: i32,
    total_dist_m: u32,
    player_x_q8: i32,
    speed_q8: i32,
    high_gear: bool,
    steer_lean_q8: i16,
    camera_pitch_q8: i16,
    sky_scroll_q8: i32,
    crash_timer: u8,
    invuln_timer: u8,
    drifting: bool,
    offroad: bool,

    // Timer, score, route history, and feedback banners
    timer_tenths: u16,
    timer_sub_ticks: u8,
    score: u32,
    high_score: u32,
    overtakes: u16,
    route_bits: u8,
    stages_cleared: u8,
    checkpoint_flash: u8,
    last_time_bonus: u8,

    // Deterministic rolling roadside props & NPC traffic
    next_prop_m: i32,
    next_traffic_m: i32,
    rng: Rng32,
    props: [RoadProp; MAX_PROPS],
    traffic: [TrafficCar; MAX_TRAFFIC],

    controls: DriverControls,
    synth: BadgerSunsetSynth,
}

impl BadgerSunsetSession {
    /// Creates a new Badger Sunset session starting on Stage 1 (`Sunset Beach`, English).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a new Badger Sunset session with explicit display language.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        let mut session = Self {
            language,
            stage: StageNode::START,
            phase: GamePhase::Playing,
            tick_counter: 0,
            tick_accum_ms: 0,
            last_now_ms: None,
            player_z_q8: 0,
            total_dist_m: 0,
            player_x_q8: 0,
            speed_q8: 4_800, // Rolling start (~68 km/h) so the highway is immediately alive
            high_gear: true,
            steer_lean_q8: 0,
            camera_pitch_q8: 0,
            sky_scroll_q8: 0,
            crash_timer: 0,
            invuln_timer: 0,
            drifting: false,
            offroad: false,
            timer_tenths: INITIAL_TIMER_TENTHS,
            timer_sub_ticks: 0,
            score: 0,
            high_score: 0,
            overtakes: 0,
            route_bits: 0,
            stages_cleared: 0,
            checkpoint_flash: 0,
            last_time_bonus: 0,
            next_prop_m: 16,
            next_traffic_m: 48,
            rng: Rng32::new(0xB4D6_5E71),
            props: [RoadProp::EMPTY; MAX_PROPS],
            traffic: [TrafficCar::EMPTY; MAX_TRAFFIC],
            controls: DriverControls::new(),
            synth: BadgerSunsetSynth::new(),
        };
        session.populate_stage_window();
        session
    }

    /// Resets the run back to Stage 1 (`Sunset Beach`) while preserving high score and radio.
    pub fn restart(&mut self) {
        let high = self.high_score.max(self.score);
        let lang = self.language;
        let station = self.synth.station();
        let toggle = self.synth.toggle();
        *self = Self::with_language(lang);
        self.high_score = high;
        self.synth.set_station(station);
        if toggle == SoundToggle::Muted {
            self.synth.toggle_mute();
        }
    }

    /// Jumps directly to a specific [`StageNode`] (useful for preview snapshots & unit tests).
    pub fn jump_to_stage(&mut self, stage: StageNode) {
        self.stage = stage;
        self.player_z_q8 = 0;
        self.player_x_q8 = 0;
        self.next_prop_m = 16;
        self.next_traffic_m = 48;
        self.props = [RoadProp::EMPTY; MAX_PROPS];
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        self.rng = Rng32::new(
            0xB4D6_5E71u32
                .wrapping_add(u32::from(stage.tier) * 7_919)
                .wrapping_add(u32::from(stage.col) * 1_047),
        );
        self.populate_stage_window();
    }

    /// Active display language.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Active branching pyramid stage node.
    #[must_use]
    pub const fn stage(&self) -> StageNode {
        self.stage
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

    /// Current forward distance in Q8 meters within the active stage.
    #[must_use]
    pub const fn player_z_q8(&self) -> i32 {
        self.player_z_q8
    }

    /// Current forward distance in whole meters within the active stage.
    #[must_use]
    pub const fn distance_m(&self) -> i32 {
        self.player_z_q8 >> 8
    }

    /// Remaining meters to the current stage's checkpoint or goal arch.
    #[must_use]
    pub const fn remaining_m(&self) -> i32 {
        let rem = STAGE_LENGTH_M - self.distance_m();
        if rem > 0 {
            rem
        } else {
            0
        }
    }

    /// Total distance driven across all stages in meters.
    #[must_use]
    pub const fn total_distance_m(&self) -> u32 {
        self.total_dist_m
    }

    /// Current lateral roadster coordinate (`Q8`).
    #[must_use]
    pub const fn player_x_q8(&self) -> i32 {
        self.player_x_q8
    }

    /// Current roadster speed in `Q8` m/s.
    #[must_use]
    pub const fn speed_q8(&self) -> i32 {
        self.speed_q8
    }

    /// Current roadster speed in km/h (`0..=320`).
    #[must_use]
    pub const fn speed_kmh(&self) -> u16 {
        let kmh = (self.speed_q8 * 36) / (10 * Q8_ONE);
        if kmh < 0 {
            0
        } else if kmh > 350 {
            350
        } else {
            kmh as u16
        }
    }

    /// Returns `true` when in `HIGH` gear, `false` in `LOW` gear.
    #[must_use]
    pub const fn is_high_gear(&self) -> bool {
        self.high_gear
    }

    /// Visual steering bank/lean (`-256..=256`).
    #[must_use]
    pub const fn steer_lean_q8(&self) -> i16 {
        self.steer_lean_q8
    }

    /// Camera pitch offset from rolling hills (`Q8`).
    #[must_use]
    pub const fn camera_pitch_q8(&self) -> i16 {
        self.camera_pitch_q8
    }

    /// Horizontal parallax sky scroll accumulated from curves (`Q8`).
    #[must_use]
    pub const fn sky_scroll_q8(&self) -> i32 {
        self.sky_scroll_q8
    }

    /// Remaining crash spinout timer (`0` = normal driving).
    #[must_use]
    pub const fn crash_timer(&self) -> u8 {
        self.crash_timer
    }

    /// Returns `true` when brake lights should glow brightly.
    #[must_use]
    pub const fn is_braking(&self) -> bool {
        self.controls.is_braking()
    }

    /// Returns `true` when drifting hard through a corner at high speed.
    #[must_use]
    pub const fn is_drifting(&self) -> bool {
        self.drifting
    }

    /// Returns `true` when the roadster's tires are off the asphalt shoulder.
    #[must_use]
    pub const fn is_offroad(&self) -> bool {
        self.offroad
    }

    /// Remaining countdown timer in whole seconds (rounded up).
    #[must_use]
    pub const fn timer_secs(&self) -> u16 {
        self.timer_tenths.div_ceil(10)
    }

    /// Remaining countdown timer in tenths of a second.
    #[must_use]
    pub const fn timer_tenths(&self) -> u16 {
        self.timer_tenths
    }

    /// Current arcade score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    /// Best score achieved in this session.
    #[must_use]
    pub const fn high_score(&self) -> u32 {
        self.high_score
    }

    /// Number of NPC traffic cars cleanly overtaken.
    #[must_use]
    pub const fn overtakes(&self) -> u16 {
        self.overtakes
    }

    /// Number of stages completed (`0..=5`).
    #[must_use]
    pub const fn stages_cleared(&self) -> u8 {
        self.stages_cleared
    }

    /// Non-zero during the celebratory checkpoint time-extension flash.
    #[must_use]
    pub const fn checkpoint_flash(&self) -> u8 {
        self.checkpoint_flash
    }

    /// Last checkpoint time bonus in seconds.
    #[must_use]
    pub const fn last_time_bonus(&self) -> u8 {
        self.last_time_bonus
    }

    /// Currently tuned car radio station.
    #[must_use]
    pub const fn radio_station(&self) -> RadioStation {
        self.synth.station()
    }

    /// Audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Active roadside props slice for rendering.
    #[must_use]
    pub const fn props(&self) -> &[RoadProp; MAX_PROPS] {
        &self.props
    }

    /// Active NPC traffic slice for rendering.
    #[must_use]
    pub const fn traffic(&self) -> &[TrafficCar; MAX_TRAFFIC] {
        &self.traffic
    }

    /// Deterministic test helper: clears traffic and sets a single car at `(rel_m, x_q8)`.
    pub fn set_single_test_traffic(&mut self, kind: CarKind, rel_m: i32, x_q8: i16) {
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        if kind != CarKind::Empty {
            self.traffic[0] = TrafficCar {
                z_q8: self.player_z_q8 + rel_m * Q8_ONE,
                x_q8,
                speed_q8: 120,
                kind,
                color_idx: 0,
                overtaken: 0,
                lane: 0,
            };
        }
    }

    /// Deterministic test helper: advances player directly to `dist_m` within the current stage.
    pub fn set_distance_m(&mut self, dist_m: i32) {
        self.player_z_q8 = dist_m.max(0) * Q8_ONE;
        self.next_prop_m = (dist_m + 14).max(16);
        self.next_traffic_m = (dist_m + 45).max(48);
        self.props = [RoadProp::EMPTY; MAX_PROPS];
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        self.populate_stage_window();
    }

    /// Toggles LOW / HIGH gear with mechanical shift SFX.
    pub fn toggle_gear(&mut self) {
        self.high_gear = !self.high_gear;
        self.synth.trigger(SunsetSfx::GearShift {
            high: self.high_gear,
        });
    }

    /// Cycles the 80s car radio station (`FM1 CRUISE -> FM2 BREEZE -> FM3 NEON -> OFF`).
    pub fn cycle_radio(&mut self) -> RadioStation {
        self.synth.cycle_station()
    }

    /// Builds the structured telemetry sidebar rendered alongside the 3D viewport.
    #[must_use]
    pub fn hud_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language == LanguageTag::DE;
        let timer_color = if self.timer_secs() <= 10 {
            ACCENT_RED
        } else if self.checkpoint_flash > 0 {
            ACCENT_GREEN
        } else {
            ACCENT_GOLD
        };
        let time_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "ZEIT" } else { "TIME" }),
            HudText::from_args(format_args!("{:02}S", self.timer_secs())),
            HUD_LABEL,
            timer_color,
        );
        let speed_metric = HudMetric::new(
            HudText::from_str_lossy("KM/H"),
            HudText::from_args(format_args!(
                "{:03} {}",
                self.speed_kmh(),
                if self.high_gear { "HI" } else { "LO" }
            )),
            HUD_LABEL,
            if self.speed_kmh() >= 240 {
                ACCENT_CYAN
            } else {
                HUD_VALUE
            },
        );
        let radio_metric = HudMetric::new(
            HudText::from_str_lossy("RADIO"),
            HudText::from_str_lossy(self.synth.station().label()),
            HUD_LABEL,
            if self.synth.station() == RadioStation::Off {
                HUD_LABEL
            } else {
                ACCENT_PINK
            },
        );
        let score_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
            HudText::from_u32_6(self.score),
            HUD_LABEL,
            ACCENT_GOLD,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy(self.stage.short_name()),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_SUNSET,
        )
        .with_metric(time_metric)
        .with_metric(speed_metric)
        .with_metric(radio_metric)
        .with_metric(score_metric)
    }

    /// Advances the simulation by one deterministic `25 ms` tick.
    pub fn step_tick(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            self.synth
                .set_driving_state(0, self.high_gear, false, false, false);
            return false;
        }

        self.tick_counter = self.tick_counter.wrapping_add(1);
        if self.checkpoint_flash > 0 {
            self.checkpoint_flash -= 1;
        }
        if self.invuln_timer > 0 {
            self.invuln_timer -= 1;
        }

        // 1. Countdown timer (4 ticks = 0.1 s at 40 Hz).
        self.timer_sub_ticks += 1;
        if self.timer_sub_ticks >= 4 {
            self.timer_sub_ticks = 0;
            if self.timer_tenths > 0 {
                let prev_sec = self.timer_secs();
                self.timer_tenths -= 1;
                let new_sec = self.timer_secs();
                if new_sec < prev_sec && (1..=8).contains(&new_sec) {
                    self.synth.trigger(SunsetSfx::TimeWarning);
                }
            }
            if self.timer_tenths == 0 {
                self.phase = GamePhase::GameOver;
                self.high_score = self.high_score.max(self.score);
                self.synth
                    .set_driving_state(0, self.high_gear, false, false, false);
                self.synth.trigger(SunsetSfx::GameOver);
                return true;
            }
        }

        // 2. Determine road geometry at current position.
        let dist_m = self.distance_m();
        let cur_curve = self.stage.curve_at(dist_m);
        let cur_hill = self.stage.hill_slope_at(dist_m);
        let fork_gap = self.stage.fork_gap_q8(dist_m);

        // Smooth camera pitch tracking rolling hills.
        let target_pitch = (cur_hill * 32) as i16;
        self.camera_pitch_q8 += (target_pitch - self.camera_pitch_q8) / 6;

        // Check if tires are off the asphalt (outer shoulder OR fork median island).
        let abs_x = self.player_x_q8.abs();
        let outer_edge = ROAD_HALF_WIDTH_Q8 + fork_gap;
        let on_outer_shoulder = abs_x > outer_edge - 90;
        let on_fork_median = fork_gap > 140 && abs_x < fork_gap - 60;
        self.offroad = on_outer_shoulder || on_fork_median;

        // 3. Longitudinal speed & gear physics.
        let mut target_max = if self.high_gear {
            MAX_SPEED_HIGH_Q8
        } else {
            MAX_SPEED_LOW_Q8
        };
        if self.offroad {
            target_max = target_max.min(MAX_SPEED_OFFROAD_Q8);
        }

        if self.crash_timer > 0 {
            self.crash_timer -= 1;
            self.speed_q8 = (self.speed_q8 - 420).max(2_200);
            self.drifting = false;
        } else if self.controls.is_braking() {
            self.speed_q8 = (self.speed_q8 - 460).max(0);
            self.drifting = false;
        } else {
            // Smooth arcade acceleration; Gas button/Up gives extra punch, while keyboard
            // cruising still accelerates smoothly so single-key steering never stalls the car.
            let gas_bonus = if self.controls.is_gas_pressed() {
                125
            } else if self.controls.pad_active {
                45
            } else {
                95
            };
            let base_accel = if self.high_gear {
                if self.speed_q8 < 7_500 {
                    120
                } else {
                    165
                }
            } else {
                230
            };
            let accel = (base_accel * gas_bonus) / 100;
            if self.speed_q8 < target_max {
                self.speed_q8 = (self.speed_q8 + accel).min(target_max);
            } else {
                // Smooth drag down to off-road or LOW-gear cap.
                self.speed_q8 = (self.speed_q8 - 220).max(target_max);
            }
        }

        // 4. Steering, centrifugal curve pull, and drift state.
        let steer_in = i32::from(self.controls.steer_dir);
        let speed_factor = (self.speed_q8 * Q8_ONE / MAX_SPEED_HIGH_Q8).clamp(0, Q8_ONE);

        if self.crash_timer == 0 {
            let steer_vel = (steer_in * 112 * (96 + speed_factor)) >> 8;
            // Centrifugal force pushes the car outward in curves proportionally to speed².
            let curve_push = -(cur_curve * speed_factor * speed_factor) >> 15;
            self.player_x_q8 = (self.player_x_q8 + steer_vel + curve_push)
                .clamp(-OUTER_SHOULDER_Q8 - fork_gap, OUTER_SHOULDER_Q8 + fork_gap);

            // Drift triggers when steering hard or fighting a tight curve at high speed.
            self.drifting = !self.offroad
                && self.speed_kmh() > 145
                && (steer_in != 0 && cur_curve.abs() > 45 || cur_curve.abs() > 95);

            // Smooth visual steering lean.
            let target_lean = (steer_in * 240) as i16;
            self.steer_lean_q8 += (target_lean - self.steer_lean_q8) / 3;
        } else {
            // Wobble spinout visual during crash recovery.
            let wobble = if (self.crash_timer & 4) == 0 {
                220
            } else {
                -220
            };
            self.steer_lean_q8 = wobble;
            // Gently pull back toward asphalt center so player doesn't stay wedged in trees.
            self.player_x_q8 -= self.player_x_q8 / 12;
        }

        // 5. Advance forward position & parallax sky scroll.
        // At 40 Hz, dz_q8 = speed_q8 / 40.
        let dz_q8 = self.speed_q8 / 40;
        self.player_z_q8 += dz_q8;
        let dz_m = dz_q8 >> 8;
        self.total_dist_m = self.total_dist_m.saturating_add(dz_m.max(0) as u32);
        self.sky_scroll_q8 = self
            .sky_scroll_q8
            .wrapping_add((cur_curve * (dz_q8 >> 4)) >> 8);

        // Award distance score proportional to speed.
        if self.crash_timer == 0 && dz_q8 > 0 {
            let pts = ((dz_q8 >> 5) * if self.high_gear { 2 } else { 1 }).max(1) as u32;
            self.score = self.score.saturating_add(pts);
            self.high_score = self.high_score.max(self.score);
        }

        // Decay discrete keyboard holds.
        if self.controls.steer_decay > 0 {
            self.controls.steer_decay -= 1;
            if self.controls.steer_decay == 0 {
                self.controls.steer_dir = 0;
            }
        }
        if self.controls.gas_boost > 0 {
            self.controls.gas_boost -= 1;
        }
        if self.controls.brake_decay > 0 {
            self.controls.brake_decay -= 1;
        }

        // 6. Advance NPC traffic, check overtakes & collisions.
        self.update_traffic();
        self.check_prop_collisions();
        self.populate_stage_window();

        // 7. Check Checkpoint / Fork transition or Tier-5 Goal finish!
        if self.player_z_q8 >= stage_end_z_q8() {
            self.complete_stage();
        }

        // 8. Feed live engine/tire state to 48 kHz synth.
        self.synth.set_driving_state(
            self.speed_kmh(),
            self.high_gear,
            self.drifting,
            self.offroad,
            self.phase == GamePhase::Playing,
        );

        true
    }

    fn complete_stage(&mut self) {
        self.stages_cleared = self.stages_cleared.saturating_add(1);
        if self.stage.is_final() {
            // Victory! Award remaining time bonus.
            let time_pts = u32::from(self.timer_secs()) * 500;
            self.score = self.score.saturating_add(5_000 + time_pts);
            self.high_score = self.high_score.max(self.score);
            self.phase = GamePhase::Finished;
            self.synth
                .set_driving_state(0, self.high_gear, false, false, false);
            self.synth.trigger(SunsetSfx::Finish);
            return;
        }

        // Choose Left or Right branch based on player's lateral position in the fork!
        let chose_right = self.player_x_q8 >= 0;
        let next_stage = if chose_right {
            self.stage.right_next().unwrap_or(self.stage)
        } else {
            self.stage.left_next().unwrap_or(self.stage)
        };
        if chose_right && self.stage.tier < 4 {
            self.route_bits |= 1 << self.stage.tier;
        }

        let bonus_secs = self.stage.checkpoint_bonus_secs();
        self.timer_tenths = self
            .timer_tenths
            .saturating_add(u16::from(bonus_secs) * 10)
            .min(990);
        self.last_time_bonus = bonus_secs;
        self.checkpoint_flash = BANNER_TICKS;
        self.score = self.score.saturating_add(2_000);
        self.high_score = self.high_score.max(self.score);
        self.synth.trigger(SunsetSfx::Checkpoint);

        // Seamlessly transition into the chosen biome while preserving speed & momentum!
        self.stage = next_stage;
        self.player_z_q8 = 0;
        // Re-center smoothly from the chosen fork lane onto the new highway.
        self.player_x_q8 = (self.player_x_q8 / 3).clamp(-640, 640);
        self.next_prop_m = 16;
        self.next_traffic_m = 52;
        self.props = [RoadProp::EMPTY; MAX_PROPS];
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        self.populate_stage_window();
    }

    fn update_traffic(&mut self) {
        let pz = self.player_z_q8;
        let px = self.player_x_q8;
        let speed_kmh = self.speed_kmh();
        let crash_timer = self.crash_timer;
        let invuln_timer = self.invuln_timer;
        let mut crashed = false;
        let mut overtaken_now = false;

        for car in &mut self.traffic {
            if !car.is_active() {
                continue;
            }
            car.z_q8 += i32::from(car.speed_q8);
            let rel_z = car.z_q8 - pz;

            // Despawn cars far behind or past the stage end.
            if rel_z < -12 * Q8_ONE || car.z_q8 > stage_end_z_q8() - 25 * Q8_ONE {
                *car = TrafficCar::EMPTY;
                continue;
            }

            // Award clean overtake bonus when passing a car at speed.
            if car.overtaken == 0 && rel_z < 0 && crash_timer == 0 && speed_kmh > 110 {
                car.overtaken = 1;
                overtaken_now = true;
            }

            // Collision bounding box check.
            if invuln_timer == 0
                && crash_timer == 0
                && rel_z.abs() < 4 * Q8_ONE
                && (i32::from(car.x_q8) - px).abs() < 340
            {
                crashed = true;
                // Push the NPC slightly ahead so we don't overlap on the next frame.
                car.z_q8 = pz + 6 * Q8_ONE;
            }
        }

        if overtaken_now {
            self.overtakes = self.overtakes.saturating_add(1);
            self.score = self.score.saturating_add(250);
            self.high_score = self.high_score.max(self.score);
            self.synth.trigger(SunsetSfx::Overtake);
        }

        if crashed {
            self.trigger_crash();
        }
    }

    fn check_prop_collisions(&mut self) {
        if self.invuln_timer > 0 || self.crash_timer > 0 {
            return;
        }
        let pz = self.player_z_q8;
        let px = self.player_x_q8;
        let mut hit = false;

        for prop in &self.props {
            if !prop.is_solid() {
                continue;
            }
            let rel_z = prop.z_q8 - pz;
            if rel_z.abs() < 3 * Q8_ONE && (i32::from(prop.x_q8) - px).abs() < 260 {
                hit = true;
                break;
            }
        }

        if hit {
            self.trigger_crash();
        }
    }

    fn trigger_crash(&mut self) {
        self.crash_timer = CRASH_TICKS;
        self.invuln_timer = INVULN_TICKS;
        self.speed_q8 = (self.speed_q8 / 2).min(6_500);
        self.high_gear = false; // Auto-downshift to LOW for snappy recovery
        self.synth.trigger(SunsetSfx::Crash);
    }

    fn populate_stage_window(&mut self) {
        let pz = self.player_z_q8;
        let horizon_m = (pz >> 8) + DRAW_DISTANCE_M;
        let biome = self.stage.biome();

        // Recycle props behind the camera.
        for prop in &mut self.props {
            if prop.is_active() && prop.z_q8 < pz - 8 * Q8_ONE {
                *prop = RoadProp::EMPTY;
            }
        }

        // Spawn roadside props, fork signs, and checkpoint/goal arch ahead.
        while self.next_prop_m <= horizon_m && self.next_prop_m <= STAGE_LENGTH_M {
            let m = self.next_prop_m;
            if m >= STAGE_LENGTH_M {
                let arch = if self.stage.is_final() {
                    PropKind::GoalArch
                } else {
                    PropKind::CheckpointArch
                };
                self.insert_prop(RoadProp {
                    z_q8: STAGE_LENGTH_M * Q8_ONE,
                    x_q8: 0,
                    kind: arch,
                    variant: self.stage.col,
                });
                self.next_prop_m = STAGE_LENGTH_M + 100;
                break;
            }

            // Fork warning sign right before the split zone on non-final stages.
            let fork_sign_m = STAGE_LENGTH_M - FORK_ZONE_M - 10;
            if !self.stage.is_final() && (m - fork_sign_m).abs() < 12 {
                self.insert_prop(RoadProp {
                    z_q8: fork_sign_m * Q8_ONE,
                    x_q8: 0,
                    kind: PropKind::ForkSign,
                    variant: self.stage.col,
                });
            }

            let gap = self.stage.fork_gap_q8(m);
            let side_base = (ROAD_HALF_WIDTH_Q8 + gap + 420) as i16;
            let primary = biome.primary_prop();
            let secondary = biome.secondary_prop();
            let use_sec = (m % 54) < 18;
            let kind = if use_sec { secondary } else { primary };
            let variant = (self.rng.next_u32() & 3) as u8;

            // Left roadside prop
            let left_jitter = self.rng.range(260) as i16;
            self.insert_prop(RoadProp {
                z_q8: m * Q8_ONE,
                x_q8: -side_base - left_jitter,
                kind,
                variant,
            });
            // Right roadside prop (staggered slightly for natural depth)
            let right_jitter = self.rng.range(260) as i16;
            self.insert_prop(RoadProp {
                z_q8: (m + 6) * Q8_ONE,
                x_q8: side_base + right_jitter,
                kind: if use_sec { primary } else { kind },
                variant: variant.wrapping_add(1),
            });

            self.next_prop_m += 18;
        }

        // Spawn NPC traffic cars ahead (paused in the last 90 m so the fork choice stays clean).
        let traffic_limit_m = STAGE_LENGTH_M - 90;
        let spacing_m = (58 - i32::from(self.stage.difficulty()) * 3).max(32);
        while self.next_traffic_m <= horizon_m && self.next_traffic_m <= traffic_limit_m {
            let m = self.next_traffic_m;
            let lane = match self.rng.range(3) {
                0 => -1i8,
                1 => 0i8,
                _ => 1i8,
            };
            let kind = match self.rng.range(3) {
                0 => CarKind::Compact,
                1 => CarKind::Coupe,
                _ => CarKind::Van,
            };
            let color_idx = self.rng.range(5) as u8;
            // Traffic cruises at ~70-125 km/h so the player overtakes them dynamically.
            let speed_q8 = (125 + self.rng.range(90) as i16).min(220);
            self.insert_traffic(TrafficCar {
                z_q8: m * Q8_ONE,
                x_q8: lane_center_q8(lane),
                speed_q8,
                kind,
                color_idx,
                overtaken: 0,
                lane,
            });
            self.next_traffic_m += spacing_m;
        }
    }

    fn insert_prop(&mut self, prop: RoadProp) {
        for slot in &mut self.props {
            if !slot.is_active() {
                *slot = prop;
                return;
            }
        }
    }

    fn insert_traffic(&mut self, car: TrafficCar) {
        for slot in &mut self.traffic {
            if !slot.is_active() {
                *slot = car;
                return;
            }
        }
    }
}

impl Default for BadgerSunsetSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerSunsetSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerSunsetSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let Some(prev) = self.last_now_ms else {
            self.last_now_ms = Some(now_ms);
            return TickEffect::Idle;
        };
        let dt = now_ms.saturating_sub(prev).min(u64::from(MAX_TICK_DT_MS)) as u16;
        self.last_now_ms = Some(now_ms);
        self.tick_accum_ms = self.tick_accum_ms.saturating_add(dt);

        let mut changed = false;
        while self.tick_accum_ms >= STEP_INTERVAL_MS {
            self.tick_accum_ms -= STEP_INTERVAL_MS;
            if self.step_tick() {
                changed = true;
            }
        }
        if changed {
            TickEffect::MediaOnly
        } else {
            TickEffect::Idle
        }
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::Gamepad(pad) => {
                let prev = self.controls.latch_pad(pad);
                if pad.button(10) && !prev.button(10) {
                    // B10 (Start) -> Pause / Resume / Restart
                    return self.toggle_pause_or_restart();
                }
                if self.phase != GamePhase::Playing {
                    if (pad.button(3) && !prev.button(3)) || (pad.button(2) && !prev.button(2)) {
                        self.restart();
                        return true;
                    }
                    return false;
                }
                if pad.button(2) && !prev.button(2) {
                    self.toggle_gear();
                    return true;
                }
                if pad.button(4) && !prev.button(4) {
                    self.cycle_radio();
                    return true;
                }
                false
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                if self.phase == GamePhase::Playing {
                    self.controls.steer_dir = -1;
                    self.controls.steer_decay = 6;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                if self.phase == GamePhase::Playing {
                    self.controls.steer_dir = 1;
                    self.controls.steer_decay = 6;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                if self.phase == GamePhase::Playing {
                    self.controls.gas_boost = 10;
                    self.controls.brake_decay = 0;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                if self.phase == GamePhase::Playing {
                    self.controls.brake_decay = 6;
                    self.controls.gas_boost = 0;
                    true
                } else {
                    false
                }
            }
            AppInput::Char(' ') => {
                if self.phase == GamePhase::Playing {
                    self.toggle_gear();
                    true
                } else {
                    self.restart();
                    true
                }
            }
            AppInput::Char('r' | 'R') => {
                if self.phase == GamePhase::Playing {
                    self.cycle_radio();
                    true
                } else {
                    self.restart();
                    true
                }
            }
            AppInput::Char('p' | 'P') => self.toggle_pause_or_restart(),
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_mute();
                true
            }
            AppInput::Enter if self.phase != GamePhase::Playing => {
                self.restart();
                true
            }
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.controls.clear();
    }

    fn handle_confirm(&mut self) -> bool {
        if self.phase == GamePhase::Playing {
            self.toggle_gear();
            true
        } else {
            self.restart();
            true
        }
    }
}

impl BadgerSunsetSession {
    fn toggle_pause_or_restart(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                self.controls.clear();
                self.synth
                    .set_driving_state(0, self.high_gear, false, false, false);
                true
            }
            GamePhase::Paused => {
                self.phase = GamePhase::Playing;
                self.last_now_ms = None;
                true
            }
            GamePhase::Finished | GamePhase::GameOver => {
                self.restart();
                true
            }
        }
    }
}
