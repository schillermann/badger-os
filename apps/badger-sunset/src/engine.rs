//! Core Super-Scaler 3D coastal sunset racing simulation (`BadgerSunsetSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap,
//! zero-float) with 1–4 player splitscreen support.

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

/// Maximum simultaneous human players supported in splitscreen (`1..=4`).
pub const MAX_PLAYERS: usize = 4;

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

/// Input device assigned to an active driver slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerKind {
    /// Keyboard arrows / WASD (default for 1P when no gamepads are connected).
    Keyboard,
    /// USB/HID gamepad port `0..=3`.
    Gamepad(u8),
}

/// Cohesive held-input tracker merging discrete keyboard events and continuous Gamepad state.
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

/// Per-player convertible roadster pose, kinematics, score, and input state.
#[derive(Clone, Copy, Debug)]
pub struct DriverState {
    z_q8: i32,
    total_dist_m: u32,
    x_q8: i32,
    speed_q8: i32,
    sky_scroll_q8: i32,
    score: u32,
    steer_lean_q8: i16,
    camera_pitch_q8: i16,
    overtakes: u16,
    high_gear: bool,
    crash_timer: u8,
    invuln_timer: u8,
    drifting: bool,
    offroad: bool,
    controller: ControllerKind,
    controls: DriverControls,
}

impl DriverState {
    const fn new(controller: ControllerKind, start_x_q8: i32, start_z_q8: i32) -> Self {
        Self {
            z_q8: start_z_q8,
            total_dist_m: 0,
            x_q8: start_x_q8,
            speed_q8: 4_800, // Rolling start (~68 km/h) so the highway is immediately alive
            sky_scroll_q8: 0,
            score: 0,
            steer_lean_q8: 0,
            camera_pitch_q8: 0,
            overtakes: 0,
            high_gear: true,
            crash_timer: 0,
            invuln_timer: 0,
            drifting: false,
            offroad: false,
            controller,
            controls: DriverControls::new(),
        }
    }

    /// Forward distance in Q8 meters within the active stage.
    #[must_use]
    pub const fn z_q8(&self) -> i32 {
        self.z_q8
    }

    /// Forward distance in whole meters within the active stage.
    #[must_use]
    pub const fn distance_m(&self) -> i32 {
        self.z_q8 >> 8
    }

    /// Total distance driven across all stages in meters.
    #[must_use]
    pub const fn total_distance_m(&self) -> u32 {
        self.total_dist_m
    }

    /// Lateral roadster coordinate (`Q8`).
    #[must_use]
    pub const fn x_q8(&self) -> i32 {
        self.x_q8
    }

    /// Roadster speed in `Q8` m/s.
    #[must_use]
    pub const fn speed_q8(&self) -> i32 {
        self.speed_q8
    }

    /// Roadster speed in km/h (`0..=350`).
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

    /// Player's arcade score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    /// Number of NPC traffic cars cleanly overtaken by this driver.
    #[must_use]
    pub const fn overtakes(&self) -> u16 {
        self.overtakes
    }

    /// Assigned input device.
    #[must_use]
    pub const fn controller(&self) -> ControllerKind {
        self.controller
    }

    fn trigger_crash(&mut self) {
        self.crash_timer = CRASH_TICKS;
        self.invuln_timer = INVULN_TICKS;
        self.speed_q8 = (self.speed_q8 / 2).min(6_500);
        self.high_gear = false; // Auto-downshift to LOW for snappy recovery
    }
}

/// Hardware-blind, zero-heap Super-Scaler 3D coastal sunset racing session implementing
/// [`ArcadeGame`] and [`AudioSource`] with 1–4 player splitscreen support.
#[derive(Clone, Copy, Debug)]
pub struct BadgerSunsetSession {
    language: LanguageTag,
    connected_gamepads: u8,
    human_count: u8,
    winner_slot: Option<u8>,
    stage: StageNode,
    phase: GamePhase,
    tick_counter: u32,
    tick_accum_ms: u16,
    last_now_ms: Option<u64>,

    drivers: [DriverState; MAX_PLAYERS],

    // Shared countdown timer, high score, route history, and feedback banners
    timer_tenths: u16,
    timer_sub_ticks: u8,
    high_score: u32,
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

    synth: BadgerSunsetSynth,
}

impl BadgerSunsetSession {
    /// Creates a new 1-player Badger Sunset session starting on Stage 1 (`Sunset Beach`, English).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a new 1-player Badger Sunset session with explicit display language.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_language_and_gamepads(language, 0)
    }

    /// Creates a new 1–4 player Badger Sunset session for the connected gamepad bitmask (`bits 0..4`).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        let masked = connected_gamepads & 0x0F;
        let (controllers, human_count) = assign_controllers(masked);
        let drivers = build_starting_grid(&controllers, human_count);

        let mut session = Self {
            language,
            connected_gamepads: masked,
            human_count,
            winner_slot: None,
            stage: StageNode::START,
            phase: GamePhase::Playing,
            tick_counter: 0,
            tick_accum_ms: 0,
            last_now_ms: None,
            drivers,
            timer_tenths: INITIAL_TIMER_TENTHS,
            timer_sub_ticks: 0,
            high_score: 0,
            route_bits: 0,
            stages_cleared: 0,
            checkpoint_flash: 0,
            last_time_bonus: 0,
            next_prop_m: 16,
            next_traffic_m: 48,
            rng: Rng32::new(0xB4D6_5E71),
            props: [RoadProp::EMPTY; MAX_PROPS],
            traffic: [TrafficCar::EMPTY; MAX_TRAFFIC],
            synth: BadgerSunsetSynth::new(),
        };
        session.populate_stage_window();
        session
    }

    /// Resets the run back to Stage 1 (`Sunset Beach`) while preserving high score, radio, and players.
    pub fn restart(&mut self) {
        let high = self.high_score.max(self.top_score());
        let lang = self.language;
        let pads = self.connected_gamepads;
        let station = self.synth.station();
        let toggle = self.synth.toggle();
        *self = Self::with_language_and_gamepads(lang, pads);
        self.high_score = high;
        self.synth.set_station(station);
        if toggle == SoundToggle::Muted {
            self.synth.toggle_mute();
        }
    }

    /// Jumps directly to a specific [`StageNode`] (useful for preview snapshots & unit tests).
    pub fn jump_to_stage(&mut self, stage: StageNode) {
        self.stage = stage;
        self.winner_slot = None;
        let grid = starting_positions(self.human_count);
        for (i, driver) in self.drivers.iter_mut().enumerate() {
            driver.z_q8 = grid[i].1;
            driver.x_q8 = grid[i].0;
        }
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

    /// Number of active human players (`1..=4`).
    #[must_use]
    pub const fn human_player_count(&self) -> u8 {
        self.human_count
    }

    /// Returns the winning player slot (`0..4`) once a Tier-5 Goal arch is crossed.
    #[must_use]
    pub const fn winner_slot(&self) -> Option<u8> {
        self.winner_slot
    }

    /// Returns the state of driver `slot` (`0..MAX_PLAYERS`).
    #[must_use]
    pub const fn driver(&self, slot: usize) -> &DriverState {
        let idx = if slot < MAX_PLAYERS { slot } else { 0 };
        &self.drivers[idx]
    }

    /// Returns 1-based live race rank (`1..=4`) for `slot` among active players.
    #[must_use]
    pub fn player_rank(&self, slot: usize) -> u8 {
        let count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        if slot >= count {
            return count as u8;
        }
        let target = &self.drivers[slot];
        let mut rank = 1u8;
        for (i, other) in self.drivers.iter().take(count).enumerate() {
            if i == slot {
                continue;
            }
            let ahead = other.z_q8 > target.z_q8
                || (other.z_q8 == target.z_q8 && other.score > target.score)
                || (other.z_q8 == target.z_q8 && other.score == target.score && i < slot);
            if ahead {
                rank += 1;
            }
        }
        rank
    }

    /// Returns the index (`0..human_count`) of the currently leading driver.
    #[must_use]
    pub fn leader_slot(&self) -> usize {
        let count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        let mut best = 0usize;
        for i in 1..count {
            if self.drivers[i].z_q8 > self.drivers[best].z_q8
                || (self.drivers[i].z_q8 == self.drivers[best].z_q8
                    && self.drivers[i].score > self.drivers[best].score)
            {
                best = i;
            }
        }
        best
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

    /// Player 1 forward distance in Q8 meters within the active stage.
    #[must_use]
    pub const fn player_z_q8(&self) -> i32 {
        self.drivers[0].z_q8
    }

    /// Player 1 forward distance in whole meters within the active stage.
    #[must_use]
    pub const fn distance_m(&self) -> i32 {
        self.drivers[0].distance_m()
    }

    /// Remaining meters for Player 1 to the current stage's checkpoint or goal arch.
    #[must_use]
    pub const fn remaining_m(&self) -> i32 {
        let rem = STAGE_LENGTH_M - self.distance_m();
        if rem > 0 {
            rem
        } else {
            0
        }
    }

    /// Player 1 total distance driven across all stages in meters.
    #[must_use]
    pub const fn total_distance_m(&self) -> u32 {
        self.drivers[0].total_dist_m
    }

    /// Player 1 lateral roadster coordinate (`Q8`).
    #[must_use]
    pub const fn player_x_q8(&self) -> i32 {
        self.drivers[0].x_q8
    }

    /// Player 1 roadster speed in `Q8` m/s.
    #[must_use]
    pub const fn speed_q8(&self) -> i32 {
        self.drivers[0].speed_q8
    }

    /// Player 1 roadster speed in km/h (`0..=350`).
    #[must_use]
    pub const fn speed_kmh(&self) -> u16 {
        self.drivers[0].speed_kmh()
    }

    /// Returns `true` when Player 1 is in `HIGH` gear, `false` in `LOW` gear.
    #[must_use]
    pub const fn is_high_gear(&self) -> bool {
        self.drivers[0].high_gear
    }

    /// Player 1 visual steering bank/lean (`-256..=256`).
    #[must_use]
    pub const fn steer_lean_q8(&self) -> i16 {
        self.drivers[0].steer_lean_q8
    }

    /// Player 1 camera pitch offset from rolling hills (`Q8`).
    #[must_use]
    pub const fn camera_pitch_q8(&self) -> i16 {
        self.drivers[0].camera_pitch_q8
    }

    /// Player 1 horizontal parallax sky scroll accumulated from curves (`Q8`).
    #[must_use]
    pub const fn sky_scroll_q8(&self) -> i32 {
        self.drivers[0].sky_scroll_q8
    }

    /// Player 1 remaining crash spinout timer (`0` = normal driving).
    #[must_use]
    pub const fn crash_timer(&self) -> u8 {
        self.drivers[0].crash_timer
    }

    /// Returns `true` when Player 1's brake lights should glow brightly.
    #[must_use]
    pub const fn is_braking(&self) -> bool {
        self.drivers[0].is_braking()
    }

    /// Returns `true` when Player 1 is drifting hard through a corner at high speed.
    #[must_use]
    pub const fn is_drifting(&self) -> bool {
        self.drivers[0].drifting
    }

    /// Returns `true` when Player 1's tires are off the asphalt shoulder.
    #[must_use]
    pub const fn is_offroad(&self) -> bool {
        self.drivers[0].offroad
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

    /// Player 1 current arcade score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.drivers[0].score
    }

    /// Highest score among all active players in this run.
    #[must_use]
    pub fn top_score(&self) -> u32 {
        let count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        let mut top = 0u32;
        for driver in self.drivers.iter().take(count) {
            if driver.score > top {
                top = driver.score;
            }
        }
        top
    }

    /// Best score achieved in this session.
    #[must_use]
    pub const fn high_score(&self) -> u32 {
        self.high_score
    }

    /// Number of NPC traffic cars cleanly overtaken by Player 1.
    #[must_use]
    pub const fn overtakes(&self) -> u16 {
        self.drivers[0].overtakes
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

    /// Deterministic test helper: clears traffic and sets a single car at `(rel_m, x_q8)` ahead of P1.
    pub fn set_single_test_traffic(&mut self, kind: CarKind, rel_m: i32, x_q8: i16) {
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        if kind != CarKind::Empty {
            self.traffic[0] = TrafficCar {
                z_q8: self.drivers[0].z_q8 + rel_m * Q8_ONE,
                x_q8,
                speed_q8: 120,
                kind,
                color_idx: 0,
                overtaken: 0,
                lane: 0,
            };
        }
    }

    /// Deterministic test helper: advances all active players directly to `dist_m` within the current stage.
    pub fn set_distance_m(&mut self, dist_m: i32) {
        let z = dist_m.max(0) * Q8_ONE;
        let count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        for driver in self.drivers.iter_mut().take(count) {
            driver.z_q8 = z;
        }
        self.next_prop_m = (dist_m + 14).max(16);
        self.next_traffic_m = (dist_m + 45).max(48);
        self.props = [RoadProp::EMPTY; MAX_PROPS];
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        self.populate_stage_window();
    }

    /// Toggles LOW / HIGH gear for Player 1 with mechanical shift SFX.
    pub fn toggle_gear(&mut self) {
        self.toggle_gear_for(0);
    }

    /// Toggles LOW / HIGH gear for driver `slot` (`0..MAX_PLAYERS`) with mechanical shift SFX.
    pub fn toggle_gear_for(&mut self, slot: usize) {
        if slot >= MAX_PLAYERS {
            return;
        }
        self.drivers[slot].high_gear = !self.drivers[slot].high_gear;
        self.synth.trigger(SunsetSfx::GearShift {
            high: self.drivers[slot].high_gear,
        });
    }

    /// Cycles the 80s car radio station (`FM1 CRUISE -> FM2 BREEZE -> FM3 NEON -> OFF`).
    pub fn cycle_radio(&mut self) -> RadioStation {
        self.synth.cycle_station()
    }

    /// Synchronizes connected gamepad bitmask (`bits 0..4`), hot-plugging splitscreen players.
    pub fn sync_controllers(&mut self, mask: u8) {
        let masked = mask & 0x0F;
        if masked == self.connected_gamepads {
            return;
        }
        let prev_count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        let (controllers, new_count_u8) = assign_controllers(masked);
        let new_count = usize::from(new_count_u8);
        self.connected_gamepads = masked;
        self.human_count = new_count_u8;

        let min_z = self.min_active_z_q8(prev_count);
        let grid = starting_positions(new_count_u8);
        for (i, driver) in self.drivers.iter_mut().enumerate() {
            driver.controller = controllers[i];
            if i >= prev_count && i < new_count {
                // Newly joined player spawns right into the active pack!
                driver.z_q8 = min_z;
                driver.x_q8 = grid[i].0;
                driver.speed_q8 = 4_800;
                driver.high_gear = true;
                driver.crash_timer = 0;
                driver.invuln_timer = INVULN_TICKS;
                driver.controls.clear();
            }
        }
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

        let speed_metric = if self.human_count <= 1 {
            HudMetric::new(
                HudText::from_str_lossy("KM/H"),
                HudText::from_args(format_args!(
                    "{:03} {}",
                    self.speed_kmh(),
                    if self.is_high_gear() { "HI" } else { "LO" }
                )),
                HUD_LABEL,
                if self.speed_kmh() >= 240 {
                    ACCENT_CYAN
                } else {
                    HUD_VALUE
                },
            )
        } else {
            let leader = self.leader_slot();
            HudMetric::new(
                HudText::from_str_lossy(if is_de { "FÜHRUNG" } else { "LEADER" }),
                HudText::from_args(format_args!(
                    "P{} {:03}",
                    leader + 1,
                    self.drivers[leader].speed_kmh()
                )),
                HUD_LABEL,
                ACCENT_CYAN,
            )
        };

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

        let score_metric = if self.human_count <= 1 {
            HudMetric::new(
                HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
                HudText::from_u32_6(self.drivers[0].score),
                HUD_LABEL,
                ACCENT_GOLD,
            )
            .with_dim_leading_zeros()
        } else {
            HudMetric::new(
                HudText::from_args(format_args!(
                    "{}P {}",
                    self.human_count,
                    if is_de { "TOP" } else { "BEST" }
                )),
                HudText::from_u32_6(self.top_score()),
                HUD_LABEL,
                ACCENT_GOLD,
            )
            .with_dim_leading_zeros()
        };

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
            let leader = self.leader_slot();
            self.synth
                .set_driving_state(0, self.drivers[leader].high_gear, false, false, false);
            return false;
        }

        let active_count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        self.tick_counter = self.tick_counter.wrapping_add(1);
        if self.checkpoint_flash > 0 {
            self.checkpoint_flash -= 1;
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
                self.high_score = self.high_score.max(self.top_score());
                let leader = self.leader_slot();
                self.synth.set_driving_state(
                    0,
                    self.drivers[leader].high_gear,
                    false,
                    false,
                    false,
                );
                self.synth.trigger(SunsetSfx::GameOver);
                return true;
            }
        }

        // 2–5. Step kinematics for every active human driver.
        let stage = self.stage;
        let mut best_score = self.high_score;
        for driver in self.drivers.iter_mut().take(active_count) {
            step_driver(driver, stage);
            if driver.score > best_score {
                best_score = driver.score;
            }
        }
        self.high_score = best_score;

        // 5b. Gentle lateral bump separation between human convertibles so they never overlap.
        if active_count > 1 {
            for i in 0..active_count {
                for j in (i + 1)..active_count {
                    let rel_z = (self.drivers[i].z_q8 - self.drivers[j].z_q8).abs();
                    let dx = self.drivers[i].x_q8 - self.drivers[j].x_q8;
                    if rel_z < 4 * Q8_ONE && dx.abs() < 320 {
                        let push = if dx >= 0 { 90 } else { -90 };
                        let fork_i = stage.fork_gap_q8(self.drivers[i].distance_m());
                        let fork_j = stage.fork_gap_q8(self.drivers[j].distance_m());
                        self.drivers[i].x_q8 = (self.drivers[i].x_q8 + push)
                            .clamp(-OUTER_SHOULDER_Q8 - fork_i, OUTER_SHOULDER_Q8 + fork_i);
                        self.drivers[j].x_q8 = (self.drivers[j].x_q8 - push)
                            .clamp(-OUTER_SHOULDER_Q8 - fork_j, OUTER_SHOULDER_Q8 + fork_j);
                    }
                }
            }
        }

        // 6. Advance NPC traffic, check overtakes & collisions for all active drivers.
        self.update_traffic(active_count);
        self.check_prop_collisions(active_count);
        self.populate_stage_window();

        // 7. Check Checkpoint / Fork transition or Tier-5 Goal finish!
        let end_z = stage_end_z_q8();
        let mut finisher: Option<usize> = None;
        for i in 0..active_count {
            if self.drivers[i].z_q8 >= end_z {
                match finisher {
                    None => finisher = Some(i),
                    Some(prev) if self.drivers[i].z_q8 > self.drivers[prev].z_q8 => {
                        finisher = Some(i);
                    }
                    _ => {}
                }
            }
        }
        if let Some(leader_idx) = finisher {
            self.complete_stage(leader_idx, active_count);
        }

        // 8. Feed live engine/tire state of the leading driver to the 48 kHz synth.
        let lead = &self.drivers[self.leader_slot()];
        self.synth.set_driving_state(
            lead.speed_kmh(),
            lead.high_gear,
            lead.drifting,
            lead.offroad,
            self.phase == GamePhase::Playing,
        );

        true
    }

    fn complete_stage(&mut self, leader_idx: usize, active_count: usize) {
        self.stages_cleared = self.stages_cleared.saturating_add(1);
        if self.stage.is_final() {
            // Victory! Award remaining time bonus to the winner.
            let time_pts = u32::from(self.timer_secs()) * 500;
            self.drivers[leader_idx].score = self.drivers[leader_idx]
                .score
                .saturating_add(5_000 + time_pts);
            self.high_score = self.high_score.max(self.top_score());
            self.winner_slot = Some(leader_idx as u8);
            self.phase = GamePhase::Finished;
            self.synth.set_driving_state(
                0,
                self.drivers[leader_idx].high_gear,
                false,
                false,
                false,
            );
            self.synth.trigger(SunsetSfx::Finish);
            return;
        }

        // Choose Left or Right branch based on the leading driver's lateral position in the fork!
        let chose_right = self.drivers[leader_idx].x_q8 >= 0;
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
        for (i, driver) in self.drivers.iter_mut().enumerate().take(active_count) {
            let stage_pts = if i == leader_idx && active_count > 1 {
                2_500
            } else {
                2_000
            };
            driver.score = driver.score.saturating_add(stage_pts);
        }
        self.high_score = self.high_score.max(self.top_score());
        self.synth.trigger(SunsetSfx::Checkpoint);

        // Seamlessly transition into the chosen biome while preserving speed & momentum!
        let leader_z = self.drivers[leader_idx].z_q8;
        self.stage = next_stage;
        for driver in self.drivers.iter_mut().take(active_count) {
            if active_count == 1 {
                driver.z_q8 = 0;
                // Re-center smoothly from the chosen fork lane onto the new highway.
                driver.x_q8 = (driver.x_q8 / 3).clamp(-640, 640);
            } else {
                // Keep multiplayer pack tight while rewarding the stage leader with a small edge.
                let deficit_m = ((leader_z - driver.z_q8) >> 8).clamp(0, 12);
                driver.z_q8 = (6 - (deficit_m / 2)).max(0) * Q8_ONE;
                driver.x_q8 = (driver.x_q8 / 3).clamp(-640, 640);
            }
        }
        self.next_prop_m = 16;
        self.next_traffic_m = 52;
        self.props = [RoadProp::EMPTY; MAX_PROPS];
        self.traffic = [TrafficCar::EMPTY; MAX_TRAFFIC];
        self.populate_stage_window();
    }

    fn update_traffic(&mut self, active_count: usize) {
        let min_z = self.min_active_z_q8(active_count);
        let mut any_overtake = false;
        let mut crashed_mask = 0u8;

        for car in &mut self.traffic {
            if !car.is_active() {
                continue;
            }
            car.z_q8 += i32::from(car.speed_q8);

            // Despawn cars far behind the trailing player or past the stage end.
            if car.z_q8 < min_z - 12 * Q8_ONE || car.z_q8 > stage_end_z_q8() - 25 * Q8_ONE {
                *car = TrafficCar::EMPTY;
                continue;
            }

            for (i, driver) in self.drivers.iter_mut().take(active_count).enumerate() {
                let rel_z = car.z_q8 - driver.z_q8;
                let bit = 1u8 << i;

                // Award clean overtake bonus once per driver when passing at speed.
                if (car.overtaken & bit) == 0
                    && rel_z < 0
                    && driver.crash_timer == 0
                    && driver.speed_kmh() > 110
                {
                    car.overtaken |= bit;
                    driver.overtakes = driver.overtakes.saturating_add(1);
                    driver.score = driver.score.saturating_add(250);
                    any_overtake = true;
                }

                // Collision bounding box check.
                if driver.invuln_timer == 0
                    && driver.crash_timer == 0
                    && rel_z.abs() < 4 * Q8_ONE
                    && (i32::from(car.x_q8) - driver.x_q8).abs() < 340
                {
                    crashed_mask |= bit;
                    // Push the NPC slightly ahead so we don't overlap on the next frame.
                    car.z_q8 = driver.z_q8 + 6 * Q8_ONE;
                }
            }
        }

        if any_overtake {
            self.high_score = self.high_score.max(self.top_score());
            self.synth.trigger(SunsetSfx::Overtake);
        }

        if crashed_mask != 0 {
            for (i, driver) in self.drivers.iter_mut().take(active_count).enumerate() {
                if (crashed_mask & (1u8 << i)) != 0 {
                    driver.trigger_crash();
                }
            }
            self.synth.trigger(SunsetSfx::Crash);
        }
    }

    fn check_prop_collisions(&mut self, active_count: usize) {
        let mut crashed_mask = 0u8;

        for (i, driver) in self.drivers.iter().take(active_count).enumerate() {
            if driver.invuln_timer > 0 || driver.crash_timer > 0 {
                continue;
            }
            let pz = driver.z_q8;
            let px = driver.x_q8;
            for prop in &self.props {
                if !prop.is_solid() {
                    continue;
                }
                let rel_z = prop.z_q8 - pz;
                if rel_z.abs() < 3 * Q8_ONE && (i32::from(prop.x_q8) - px).abs() < 260 {
                    crashed_mask |= 1u8 << i;
                    break;
                }
            }
        }

        if crashed_mask != 0 {
            for (i, driver) in self.drivers.iter_mut().take(active_count).enumerate() {
                if (crashed_mask & (1u8 << i)) != 0 {
                    driver.trigger_crash();
                }
            }
            self.synth.trigger(SunsetSfx::Crash);
        }
    }

    fn populate_stage_window(&mut self) {
        let active_count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        let min_z = self.min_active_z_q8(active_count);
        let max_z = self.max_active_z_q8(active_count);
        let horizon_m = (max_z >> 8) + DRAW_DISTANCE_M;
        let biome = self.stage.biome();

        // Recycle props behind the trailing camera.
        for prop in &mut self.props {
            if prop.is_active() && prop.z_q8 < min_z - 8 * Q8_ONE {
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
            // Traffic cruises at ~70-125 km/h so players overtake them dynamically.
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

    fn min_active_z_q8(&self, active_count: usize) -> i32 {
        let count = active_count.clamp(1, MAX_PLAYERS);
        let mut min_z = self.drivers[0].z_q8;
        for driver in self.drivers.iter().take(count).skip(1) {
            if driver.z_q8 < min_z {
                min_z = driver.z_q8;
            }
        }
        min_z
    }

    fn max_active_z_q8(&self, active_count: usize) -> i32 {
        let count = active_count.clamp(1, MAX_PLAYERS);
        let mut max_z = self.drivers[0].z_q8;
        for driver in self.drivers.iter().take(count).skip(1) {
            if driver.z_q8 > max_z {
                max_z = driver.z_q8;
            }
        }
        max_z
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

    fn slot_for_gamepad(&self, pad_id: u8) -> Option<usize> {
        let count = usize::from(self.human_count.clamp(1, MAX_PLAYERS as u8));
        for (i, driver) in self.drivers.iter().enumerate().take(count) {
            if driver.controller == ControllerKind::Gamepad(pad_id) {
                return Some(i);
            }
        }
        // In 1P keyboard-default mode, still allow Gamepad 0 to drive P1 seamlessly.
        if count == 1 && pad_id == 0 {
            return Some(0);
        }
        None
    }

    fn toggle_pause_or_restart(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                for driver in &mut self.drivers {
                    driver.controls.clear();
                }
                let leader = self.leader_slot();
                self.synth.set_driving_state(
                    0,
                    self.drivers[leader].high_gear,
                    false,
                    false,
                    false,
                );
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
                let Some(slot) = self.slot_for_gamepad(pad.pad_id()) else {
                    return false;
                };
                let prev = self.drivers[slot].controls.latch_pad(pad);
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
                    self.toggle_gear_for(slot);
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
                    self.drivers[0].controls.steer_dir = -1;
                    self.drivers[0].controls.steer_decay = 6;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                if self.phase == GamePhase::Playing {
                    self.drivers[0].controls.steer_dir = 1;
                    self.drivers[0].controls.steer_decay = 6;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                if self.phase == GamePhase::Playing {
                    self.drivers[0].controls.gas_boost = 10;
                    self.drivers[0].controls.brake_decay = 0;
                    true
                } else {
                    false
                }
            }
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                if self.phase == GamePhase::Playing {
                    self.drivers[0].controls.brake_decay = 6;
                    self.drivers[0].controls.gas_boost = 0;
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
        for driver in &mut self.drivers {
            driver.controls.clear();
        }
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.sync_controllers(mask);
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

fn step_driver(driver: &mut DriverState, stage: StageNode) {
    if driver.invuln_timer > 0 {
        driver.invuln_timer -= 1;
    }

    // 2. Determine road geometry at current position.
    let dist_m = driver.distance_m();
    let cur_curve = stage.curve_at(dist_m);
    let cur_hill = stage.hill_slope_at(dist_m);
    let fork_gap = stage.fork_gap_q8(dist_m);

    // Smooth camera pitch tracking rolling hills.
    let target_pitch = (cur_hill * 32) as i16;
    driver.camera_pitch_q8 += (target_pitch - driver.camera_pitch_q8) / 6;

    // Check if tires are off the asphalt (outer shoulder OR fork median island).
    let abs_x = driver.x_q8.abs();
    let outer_edge = ROAD_HALF_WIDTH_Q8 + fork_gap;
    let on_outer_shoulder = abs_x > outer_edge - 90;
    let on_fork_median = fork_gap > 140 && abs_x < fork_gap - 60;
    driver.offroad = on_outer_shoulder || on_fork_median;

    // 3. Longitudinal speed & gear physics.
    let mut target_max = if driver.high_gear {
        MAX_SPEED_HIGH_Q8
    } else {
        MAX_SPEED_LOW_Q8
    };
    if driver.offroad {
        target_max = target_max.min(MAX_SPEED_OFFROAD_Q8);
    }

    if driver.crash_timer > 0 {
        driver.crash_timer -= 1;
        driver.speed_q8 = (driver.speed_q8 - 420).max(2_200);
        driver.drifting = false;
    } else if driver.controls.is_braking() {
        driver.speed_q8 = (driver.speed_q8 - 460).max(0);
        driver.drifting = false;
    } else {
        // Smooth arcade acceleration; Gas button/Up gives extra punch, while keyboard
        // cruising still accelerates smoothly so single-key steering never stalls the car.
        let gas_bonus = if driver.controls.is_gas_pressed() {
            125
        } else if driver.controls.pad_active {
            45
        } else {
            95
        };
        let base_accel = if driver.high_gear {
            if driver.speed_q8 < 7_500 {
                120
            } else {
                165
            }
        } else {
            230
        };
        let accel = (base_accel * gas_bonus) / 100;
        if driver.speed_q8 < target_max {
            driver.speed_q8 = (driver.speed_q8 + accel).min(target_max);
        } else {
            // Smooth drag down to off-road or LOW-gear cap.
            driver.speed_q8 = (driver.speed_q8 - 220).max(target_max);
        }
    }

    // 4. Steering, centrifugal curve pull, and drift state.
    let steer_in = i32::from(driver.controls.steer_dir);
    let speed_factor = (driver.speed_q8 * Q8_ONE / MAX_SPEED_HIGH_Q8).clamp(0, Q8_ONE);

    if driver.crash_timer == 0 {
        let steer_vel = (steer_in * 112 * (96 + speed_factor)) >> 8;
        // Centrifugal force pushes the car outward in curves proportionally to speed².
        let curve_push = -(cur_curve * speed_factor * speed_factor) >> 15;
        driver.x_q8 = (driver.x_q8 + steer_vel + curve_push)
            .clamp(-OUTER_SHOULDER_Q8 - fork_gap, OUTER_SHOULDER_Q8 + fork_gap);

        // Drift triggers when steering hard or fighting a tight curve at high speed.
        driver.drifting = !driver.offroad
            && driver.speed_kmh() > 145
            && (steer_in != 0 && cur_curve.abs() > 45 || cur_curve.abs() > 95);

        // Smooth visual steering lean.
        let target_lean = (steer_in * 240) as i16;
        driver.steer_lean_q8 += (target_lean - driver.steer_lean_q8) / 3;
    } else {
        // Wobble spinout visual during crash recovery.
        let wobble = if (driver.crash_timer & 4) == 0 {
            220
        } else {
            -220
        };
        driver.steer_lean_q8 = wobble;
        // Gently pull back toward asphalt center so player doesn't stay wedged in trees.
        driver.x_q8 -= driver.x_q8 / 12;
    }

    // 5. Advance forward position & parallax sky scroll.
    // At 40 Hz, dz_q8 = speed_q8 / 40.
    let dz_q8 = driver.speed_q8 / 40;
    driver.z_q8 += dz_q8;
    let dz_m = dz_q8 >> 8;
    driver.total_dist_m = driver.total_dist_m.saturating_add(dz_m.max(0) as u32);
    driver.sky_scroll_q8 = driver
        .sky_scroll_q8
        .wrapping_add((cur_curve * (dz_q8 >> 4)) >> 8);

    // Award distance score proportional to speed.
    if driver.crash_timer == 0 && dz_q8 > 0 {
        let pts = ((dz_q8 >> 5) * if driver.high_gear { 2 } else { 1 }).max(1) as u32;
        driver.score = driver.score.saturating_add(pts);
    }

    // Decay discrete keyboard holds.
    if driver.controls.steer_decay > 0 {
        driver.controls.steer_decay -= 1;
        if driver.controls.steer_decay == 0 {
            driver.controls.steer_dir = 0;
        }
    }
    if driver.controls.gas_boost > 0 {
        driver.controls.gas_boost -= 1;
    }
    if driver.controls.brake_decay > 0 {
        driver.controls.brake_decay -= 1;
    }
}

fn assign_controllers(mask: u8) -> ([ControllerKind; MAX_PLAYERS], u8) {
    let mut controllers = [ControllerKind::Keyboard; MAX_PLAYERS];
    let mut human_count = 0u8;
    for pad in 0..(MAX_PLAYERS as u8) {
        if (mask & (1 << pad)) != 0 {
            controllers[usize::from(human_count)] = ControllerKind::Gamepad(pad);
            human_count += 1;
        }
    }
    if human_count == 0 {
        controllers[0] = ControllerKind::Keyboard;
        human_count = 1;
    }
    (controllers, human_count)
}

fn starting_positions(human_count: u8) -> [(i32, i32); MAX_PLAYERS] {
    match human_count {
        0 | 1 => [(0, 0), (0, 0), (0, 0), (0, 0)],
        2 => [(-420, 0), (420, 0), (0, 0), (0, 0)],
        3 => [(-560, 0), (0, 0), (560, 0), (0, 0)],
        _ => [(-560, 4 * Q8_ONE), (560, 4 * Q8_ONE), (-220, 0), (220, 0)],
    }
}

fn build_starting_grid(
    controllers: &[ControllerKind; MAX_PLAYERS],
    human_count: u8,
) -> [DriverState; MAX_PLAYERS] {
    let pos = starting_positions(human_count);
    [
        DriverState::new(controllers[0], pos[0].0, pos[0].1),
        DriverState::new(controllers[1], pos[1].0, pos[1].1),
        DriverState::new(controllers[2], pos[2].0, pos[2].1),
        DriverState::new(controllers[3], pos[3].0, pos[3].1),
    ]
}
