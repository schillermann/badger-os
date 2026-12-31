//! Core Badger Zero session state machine, 1P–4P USB gamepad + keyboard input handling,
//! craft-to-craft collisions, Grand Prix cup progression, and [`ArcadeGame`] implementation
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, MediaSurfaceSource, TickEffect,
};

use crate::ai::AutoPilot;
use crate::entity::{
    ControllerKind, HoverCraft, LeagueClass, MachineKind, RacerInput, CUP_POINTS, MAX_PLAYERS,
    MAX_RACERS,
};
use crate::mode7::{FrameSpriteCache, RaceScene, BADGER_ZERO_SURFACE_ID};
use crate::select::{sample_results_row, sample_select_row, sample_setup_row, PlayerSelectSlot};
use crate::sound::{BadgerZeroSynth, SoundToggle, ZeroSfx};
use crate::track::{CupId, TrackId, TrackMap, SURFACE_HEIGHT, TRACKS_PER_CUP};

/// Fixed simulation step interval in milliseconds (~30 Hz).
pub const STEP_INTERVAL_MS: u64 = 33;

const COUNTDOWN_STEP_TICKS: u16 = 22;
const GO_BANNER_TICKS: u8 = 24;

// Standard 1-indexed 12-button USB HID gamepad mapping matching Badger Arcade.
const BTN_B1: u8 = 1; // Y / Triangle: Side-Attack
const BTN_B2: u8 = 2; // A / Cross: Accelerate / Confirm
const BTN_B3: u8 = 3; // B / Circle: Boost (Lap 2+) / Back
const BTN_B4: u8 = 4; // X / Square: Brake
const BTN_L1: u8 = 5; // L1: Lean / Air-Brake Left
const BTN_R1: u8 = 6; // R1: Lean / Air-Brake Right
const BTN_L2: u8 = 7; // L2: Brake (alt)
const BTN_R2: u8 = 8; // R2: Accelerate (alt)
const BTN_START: u8 = 10; // Start: Pause / Quick Start

/// High-level lifecycle phase of [`BadgerZeroSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    Setup,
    MachineSelect,
    Countdown { ticks_left: u16 },
    Racing,
    Paused,
    RaceOver { winner: u8 },
    CupOver { champion: u8 },
}

#[derive(Clone, Copy, Default)]
struct KeyboardDriver {
    steer: i8,
    steer_ticks: u8,
    cruise: bool,
    brake_ticks: u8,
    lean_left_ticks: u8,
    lean_right_ticks: u8,
    boost_pending: bool,
    attack_pending: bool,
}

impl KeyboardDriver {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn sample(&mut self) -> RacerInput {
        let steer = if self.steer_ticks > 0 {
            self.steer_ticks -= 1;
            self.steer
        } else {
            0
        };
        let brake = if self.brake_ticks > 0 {
            self.brake_ticks -= 1;
            true
        } else {
            false
        };
        let lean_left = if self.lean_left_ticks > 0 {
            self.lean_left_ticks -= 1;
            true
        } else {
            false
        };
        let lean_right = if self.lean_right_ticks > 0 {
            self.lean_right_ticks -= 1;
            true
        } else {
            false
        };
        let boost = self.boost_pending;
        self.boost_pending = false;
        let side_attack = self.attack_pending;
        self.attack_pending = false;
        RacerInput {
            steer,
            accelerate: self.cruise && !brake,
            brake,
            lean_left,
            lean_right,
            boost,
            side_attack,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct FrameClock {
    last_ms: Option<u64>,
    accum_ms: u64,
}

impl FrameClock {
    const fn new() -> Self {
        Self {
            last_ms: None,
            accum_ms: 0,
        }
    }

    fn suspend(&mut self) {
        self.last_ms = None;
        self.accum_ms = 0;
    }

    fn collect_steps(&mut self, now_ms: u64, active: bool) -> u32 {
        if !active {
            self.last_ms = Some(now_ms);
            self.accum_ms = 0;
            return 0;
        }
        let Some(prev) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return 0;
        };
        self.last_ms = Some(now_ms);
        let dt = now_ms.saturating_sub(prev).min(STEP_INTERVAL_MS * 4);
        self.accum_ms = self.accum_ms.saturating_add(dt);
        let mut steps = 0u32;
        while self.accum_ms >= STEP_INTERVAL_MS && steps < 4 {
            self.accum_ms -= STEP_INTERVAL_MS;
            steps += 1;
        }
        steps
    }
}

/// Complete, zero-heap, 1P–4P splitscreen anti-gravity Grand Prix session.
pub struct BadgerZeroSession {
    language: LanguageTag,
    phase: GamePhase,
    setup_focus: u8, // 0 = Cup, 1 = Track, 2 = League, 3 = Select Machines
    cup_id: CupId,
    track_id: TrackId,
    league: LeagueClass,
    cup_race_index: u8,
    track: TrackMap,
    connected_gamepads: u8, // bits 0..4 (up to 4 USB controllers)
    human_count: u8,        // 1..=4
    select_slots: [PlayerSelectSlot; MAX_PLAYERS],
    crafts: [HoverCraft; MAX_RACERS],
    ranks: [u8; MAX_RACERS],
    finished_count: u8,
    go_banner_ticks: u8,
    tick: u32,
    clock: FrameClock,
    keyboard: KeyboardDriver,
    pad_states: [GamepadState; MAX_PLAYERS],
    prev_pad_states: [GamepadState; MAX_PLAYERS],
    sprite_cache: FrameSpriteCache,
    synth: BadgerZeroSynth,
}

impl BadgerZeroSession {
    /// Creates a new English 1P session with no USB gamepads connected yet.
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a new session with explicit language and connected USB gamepad bitmask (`bits 0..4`).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, gamepad_mask: u8) -> Self {
        let track_id = TrackId::NeonCity;
        let track = TrackMap::build(track_id);
        let masked = gamepad_mask & 0x0F;
        let (controllers, human_count) = assign_controllers(masked);

        let select_slots = [
            PlayerSelectSlot::new(0, controllers[0], MachineKind::BlueBadger),
            PlayerSelectSlot::new(1, controllers[1], MachineKind::GoldenVixen),
            PlayerSelectSlot::new(2, controllers[2], MachineKind::WildBoar),
            PlayerSelectSlot::new(3, controllers[3], MachineKind::NeonStingray),
        ];

        let crafts = build_grid(&track, &controllers, &select_slots);
        let mut sprite_cache = FrameSpriteCache::empty();
        sprite_cache.rebuild(&track, &crafts, human_count);

        Self {
            language,
            phase: GamePhase::Setup,
            setup_focus: 3,
            cup_id: CupId::Knight,
            track_id,
            league: LeagueClass::Standard,
            cup_race_index: 0,
            track,
            connected_gamepads: masked,
            human_count,
            select_slots,
            crafts,
            ranks: [0, 1, 2, 3, 4, 5, 6, 7],
            finished_count: 0,
            go_banner_ticks: 0,
            tick: 0,
            clock: FrameClock::new(),
            keyboard: KeyboardDriver::default(),
            pad_states: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            prev_pad_states: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            sprite_cache,
            synth: BadgerZeroSynth::new(),
        }
    }

    /// Creates a live racing snapshot for launcher preview reels on `track_id`.
    #[must_use]
    pub fn preview_racing(track_id: TrackId, advance_ticks: u32) -> Self {
        let mut session = Self::with_language_and_gamepads(LanguageTag::EN, 0);
        session.track_id = track_id;
        session.track = TrackMap::build(track_id);
        session.start_race_on_current_track();
        session.phase = GamePhase::Racing;
        session.go_banner_ticks = 0;
        // Let CPU autopilot drive P1 smoothly for crisp preview screenshots.
        session.crafts[0].set_controller(ControllerKind::Cpu);
        for _ in 0..advance_ticks {
            session.step_simulation();
        }
        session.crafts[0].set_controller(ControllerKind::Keyboard);
        session
            .sprite_cache
            .rebuild(&session.track, &session.crafts, 1);
        session
    }

    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    #[must_use]
    pub const fn cup_id(&self) -> CupId {
        self.cup_id
    }

    #[must_use]
    pub const fn track_id(&self) -> TrackId {
        self.track_id
    }

    #[must_use]
    pub const fn league(&self) -> LeagueClass {
        self.league
    }

    #[must_use]
    pub const fn human_player_count(&self) -> u8 {
        self.human_count
    }

    #[must_use]
    pub const fn crafts(&self) -> &[HoverCraft; MAX_RACERS] {
        &self.crafts
    }

    #[must_use]
    pub const fn select_slots(&self) -> &[PlayerSelectSlot; MAX_PLAYERS] {
        &self.select_slots
    }

    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.sound_toggle()
    }

    /// Directly starts racing on the currently selected track & machines (useful in tests & quick start).
    pub fn start_race(&mut self) {
        self.start_race_on_current_track();
    }

    /// Advances one fixed simulation step directly (useful for deterministic unit tests).
    pub fn step_once(&mut self) {
        self.step_simulation();
    }

    fn sync_controllers(&mut self, mask: u8) {
        let masked = mask & 0x0F;
        if masked == self.connected_gamepads {
            return;
        }
        self.connected_gamepads = masked;
        let (controllers, human_count) = assign_controllers(masked);
        self.human_count = human_count;
        for i in 0..MAX_PLAYERS {
            self.select_slots[i].set_controller(controllers[i]);
        }
        for i in 0..MAX_RACERS {
            self.crafts[i].set_controller(controllers[i]);
        }
        self.sprite_cache
            .rebuild(&self.track, &self.crafts, self.human_count);
    }

    fn start_race_on_current_track(&mut self) {
        let (controllers, human_count) = assign_controllers(self.connected_gamepads);
        self.human_count = human_count;
        let saved_points: [u16; MAX_RACERS] = core::array::from_fn(|i| self.crafts[i].cup_points());
        self.track = TrackMap::build(self.track_id);
        self.crafts = build_grid(&self.track, &controllers, &self.select_slots);
        for (i, pts) in saved_points.iter().enumerate() {
            self.crafts[i].add_cup_points(*pts);
        }
        self.ranks = [0, 1, 2, 3, 4, 5, 6, 7];
        self.finished_count = 0;
        self.go_banner_ticks = 0;
        self.keyboard.reset();
        self.phase = GamePhase::Countdown {
            ticks_left: COUNTDOWN_STEP_TICKS * 3,
        };
        self.synth.trigger(ZeroSfx::CountdownBeep);
        self.sprite_cache
            .rebuild(&self.track, &self.crafts, self.human_count);
    }

    fn advance_after_race(&mut self) {
        if usize::from(self.cup_race_index) + 1 >= TRACKS_PER_CUP {
            let mut champion = 0u8;
            let mut best = 0u16;
            for (i, c) in self.crafts.iter().enumerate() {
                if c.cup_points() >= best {
                    best = c.cup_points();
                    champion = i as u8;
                }
            }
            self.phase = GamePhase::CupOver { champion };
        } else {
            self.cup_race_index += 1;
            let cup_tracks = self.cup_id.tracks();
            let cur_pos = cup_tracks
                .iter()
                .position(|&t| t == self.track_id)
                .unwrap_or(0);
            self.track_id = cup_tracks[(cur_pos + 1) % TRACKS_PER_CUP];
            self.start_race_on_current_track();
        }
    }

    fn reset_cup(&mut self) {
        self.cup_race_index = 0;
        self.track_id = self.cup_id.tracks()[0];
        for c in &mut self.crafts {
            let slot = c.slot();
            let ctrl = c.controller();
            let mach = c.machine();
            *c = HoverCraft::on_grid(slot, ctrl, mach, &self.track);
        }
        for s in &mut self.select_slots {
            s.reset_ready();
        }
        self.phase = GamePhase::Setup;
        self.synth.set_racing_state(false, 0, false);
    }

    fn step_simulation(&mut self) {
        self.tick = self.tick.wrapping_add(1);

        match self.phase {
            GamePhase::Countdown { ticks_left } => {
                if ticks_left <= 1 {
                    self.phase = GamePhase::Racing;
                    self.go_banner_ticks = GO_BANNER_TICKS;
                    self.synth.trigger(ZeroSfx::CountdownGo);
                } else {
                    let next = ticks_left - 1;
                    if next == COUNTDOWN_STEP_TICKS * 2 || next == COUNTDOWN_STEP_TICKS {
                        self.synth.trigger(ZeroSfx::CountdownBeep);
                    }
                    self.phase = GamePhase::Countdown { ticks_left: next };
                }
                self.synth.set_racing_state(false, 0, false);
                self.sprite_cache
                    .rebuild(&self.track, &self.crafts, self.human_count);
                return;
            }
            GamePhase::Racing => {}
            _ => {
                self.synth.set_racing_state(false, 0, false);
                return;
            }
        }

        if self.go_banner_ticks > 0 {
            self.go_banner_ticks -= 1;
        }

        // Gather inputs for all 8 racers.
        let mut inputs = [RacerInput::default(); MAX_RACERS];
        for (i, craft) in self.crafts.iter().enumerate() {
            inputs[i] = if craft.is_finished() {
                AutoPilot::steer(craft, &self.track, self.tick)
            } else {
                match craft.controller() {
                    ControllerKind::Keyboard => self.keyboard.sample(),
                    ControllerKind::Gamepad(pad_id) => {
                        let idx = usize::from(pad_id.min((MAX_PLAYERS - 1) as u8));
                        decode_gamepad_drive(self.pad_states[idx], self.prev_pad_states[idx])
                    }
                    ControllerKind::Cpu => AutoPilot::steer(craft, &self.track, self.tick),
                }
            };
        }
        self.prev_pad_states = self.pad_states;

        // Step all 8 hover-craft.
        let mut finished_count = self.finished_count;
        for i in 0..MAX_RACERS {
            let is_human = self.crafts[i].controller().is_human();
            let ev = self.crafts[i].step(inputs[i], &self.track, self.league, &mut finished_count);
            if is_human {
                if ev.exploded {
                    self.synth.trigger(ZeroSfx::Explode);
                } else if ev.finished_race {
                    self.synth.trigger(ZeroSfx::FinishFanfare);
                } else if ev.completed_lap {
                    self.synth.trigger(ZeroSfx::LapChime);
                } else if ev.dashed {
                    self.synth.trigger(ZeroSfx::Dash);
                } else if ev.boosted {
                    self.synth.trigger(ZeroSfx::Boost);
                } else if ev.jumped {
                    self.synth.trigger(ZeroSfx::Jump);
                } else if ev.wall_spark {
                    self.synth.trigger(ZeroSfx::WallSpark);
                } else if ev.pit_charging && self.tick % 8 == 0 {
                    self.synth.trigger(ZeroSfx::PitCharge);
                }
            }
        }
        self.finished_count = finished_count;

        // Resolve craft-to-craft collisions & Side-Attack impacts.
        self.resolve_craft_collisions();

        // Update rankings `1st..8th`.
        self.update_rankings();

        // Update turbine audio from P1 (or fastest human craft).
        let p0 = &self.crafts[0];
        self.synth
            .set_racing_state(true, p0.speed_kmh(), p0.is_boosting());

        // Check if all human players have finished.
        let all_humans_done =
            (0..usize::from(self.human_count)).all(|i| self.crafts[i].is_finished());
        if all_humans_done {
            for (pos, &slot) in self.ranks.iter().enumerate() {
                self.crafts[usize::from(slot)].add_cup_points(CUP_POINTS[pos]);
            }
            self.phase = GamePhase::RaceOver {
                winner: self.ranks[0],
            };
            self.synth.set_racing_state(false, 0, false);
        }

        self.sprite_cache
            .rebuild(&self.track, &self.crafts, self.human_count);
    }

    fn resolve_craft_collisions(&mut self) {
        const COLLISION_DIST_TEXELS: i32 = 9;
        const COLLISION_DIST_SQ: i32 = COLLISION_DIST_TEXELS * COLLISION_DIST_TEXELS;

        for i in 0..MAX_RACERS {
            for j in (i + 1)..MAX_RACERS {
                if self.crafts[i].is_exploding() || self.crafts[j].is_exploding() {
                    continue;
                }
                // Airborne craft fly cleanly over grounded craft!
                if (self.crafts[i].airborne_texels() - self.crafts[j].airborne_texels()).abs() > 12
                {
                    continue;
                }
                let dx = self.crafts[j].x_texels() - self.crafts[i].x_texels();
                let dy = self.crafts[j].y_texels() - self.crafts[i].y_texels();
                let dist_sq = dx * dx + dy * dy;
                if dist_sq > 0 && dist_sq < COLLISION_DIST_SQ {
                    let wi = self.crafts[i].machine().stats().weight;
                    let wj = self.crafts[j].machine().stats().weight;
                    let push = 64;
                    let ix = (dx * push) / COLLISION_DIST_TEXELS;
                    let iy = (dy * push) / COLLISION_DIST_TEXELS;

                    self.crafts[i].apply_impulse(-(ix * wj) / wi.max(1), -(iy * wj) / wi.max(1));
                    self.crafts[j].apply_impulse((ix * wi) / wj.max(1), (iy * wi) / wj.max(1));

                    let i_atk = self.crafts[i].is_attacking();
                    let j_atk = self.crafts[j].is_attacking();
                    let dmg_to_j = if i_atk { 14 } else { 3 };
                    let dmg_to_i = if j_atk { 14 } else { 3 };

                    let exp_i = self.crafts[i].apply_damage(dmg_to_i);
                    let exp_j = self.crafts[j].apply_damage(dmg_to_j);

                    if self.crafts[i].controller().is_human()
                        || self.crafts[j].controller().is_human()
                    {
                        if exp_i || exp_j {
                            self.synth.trigger(ZeroSfx::Explode);
                        } else {
                            self.synth.trigger(ZeroSfx::Collision);
                        }
                    }
                }
            }
        }
    }

    fn update_rankings(&mut self) {
        let scores: [i64; MAX_RACERS] =
            core::array::from_fn(|i| self.crafts[i].progress_score(&self.track));
        for i in 1..MAX_RACERS {
            let key = self.ranks[i];
            let key_score = scores[usize::from(key)];
            let mut j = i;
            while j > 0 && scores[usize::from(self.ranks[j - 1])] < key_score {
                self.ranks[j] = self.ranks[j - 1];
                j -= 1;
            }
            self.ranks[j] = key;
        }
    }

    fn handle_setup_nav(&mut self, dir: i8, confirm: bool, vertical: bool) -> bool {
        if confirm {
            self.synth.trigger(ZeroSfx::UiConfirm);
            match self.setup_focus {
                0 => {
                    self.cup_id = self.cup_id.next();
                    self.track_id = self.cup_id.tracks()[0];
                }
                1 => {
                    self.track_id = self.track_id.next();
                    self.cup_id = self.track_id.cup();
                }
                2 => {
                    self.league = self.league.next();
                }
                _ => {
                    for s in &mut self.select_slots {
                        s.reset_ready();
                    }
                    self.phase = GamePhase::MachineSelect;
                }
            }
            return true;
        }
        if vertical {
            self.setup_focus = ((self.setup_focus as i8 + dir).rem_euclid(4)) as u8;
            self.synth.trigger(ZeroSfx::UiMove);
            return true;
        }
        if dir != 0 {
            match self.setup_focus {
                0 => {
                    self.cup_id = if dir > 0 {
                        self.cup_id.next()
                    } else {
                        self.cup_id.prev()
                    };
                    self.track_id = self.cup_id.tracks()[0];
                    self.synth.trigger(ZeroSfx::UiMove);
                    return true;
                }
                1 => {
                    self.track_id = if dir > 0 {
                        self.track_id.next()
                    } else {
                        self.track_id.prev()
                    };
                    self.cup_id = self.track_id.cup();
                    self.synth.trigger(ZeroSfx::UiMove);
                    return true;
                }
                2 => {
                    self.league = if dir > 0 {
                        self.league.next()
                    } else {
                        self.league.prev()
                    };
                    self.synth.trigger(ZeroSfx::UiMove);
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn handle_select_slot_input(
        &mut self,
        slot_idx: usize,
        dir_x: i8,
        confirm: bool,
        back: bool,
        quick_start: bool,
    ) -> bool {
        if slot_idx >= usize::from(self.human_count) {
            return false;
        }
        if quick_start {
            self.synth.trigger(ZeroSfx::UiConfirm);
            self.start_race_on_current_track();
            return true;
        }
        if back {
            if self.select_slots[slot_idx].is_ready() {
                self.select_slots[slot_idx].cancel_ready();
            } else {
                self.phase = GamePhase::Setup;
            }
            self.synth.trigger(ZeroSfx::UiMove);
            return true;
        }
        if dir_x < 0 {
            self.select_slots[slot_idx].prev_machine();
            self.synth.trigger(ZeroSfx::UiMove);
            return true;
        }
        if dir_x > 0 {
            self.select_slots[slot_idx].next_machine();
            self.synth.trigger(ZeroSfx::UiMove);
            return true;
        }
        if confirm {
            self.select_slots[slot_idx].toggle_ready();
            self.synth.trigger(ZeroSfx::UiConfirm);
            let all_ready =
                (0..usize::from(self.human_count)).all(|i| self.select_slots[i].is_ready());
            if all_ready {
                self.start_race_on_current_track();
            }
            return true;
        }
        false
    }

    fn handle_gamepad(&mut self, state: GamepadState) -> bool {
        let pad_id = state.pad_id();
        if usize::from(pad_id) >= MAX_PLAYERS {
            return false;
        }
        let idx = usize::from(pad_id);
        let prev = self.pad_states[idx];
        self.pad_states[idx] = state;

        // Rising edge detection for menu & pause actions.
        let rising_up = state.up() && !prev.up();
        let rising_down = state.down() && !prev.down();
        let rising_left = state.left() && !prev.left();
        let rising_right = state.right() && !prev.right();
        let rising_a = state.button(BTN_B2) && !prev.button(BTN_B2);
        let rising_b = state.button(BTN_B3) && !prev.button(BTN_B3);
        let rising_start = state.button(BTN_START) && !prev.button(BTN_START);

        match self.phase {
            GamePhase::Setup => {
                if rising_up {
                    self.handle_setup_nav(-1, false, true)
                } else if rising_down {
                    self.handle_setup_nav(1, false, true)
                } else if rising_left {
                    self.handle_setup_nav(-1, false, false)
                } else if rising_right {
                    self.handle_setup_nav(1, false, false)
                } else if rising_a || rising_start {
                    self.handle_setup_nav(0, true, false)
                } else {
                    false
                }
            }
            GamePhase::MachineSelect => {
                let dir_x = if rising_left {
                    -1
                } else if rising_right {
                    1
                } else {
                    0
                };
                self.handle_select_slot_input(idx, dir_x, rising_a, rising_b, rising_start)
            }
            GamePhase::Racing => {
                if rising_start {
                    self.phase = GamePhase::Paused;
                    self.synth.set_racing_state(false, 0, false);
                    true
                } else {
                    false
                }
            }
            GamePhase::Paused => {
                if rising_start || rising_a {
                    self.phase = GamePhase::Racing;
                    self.clock.suspend();
                    true
                } else {
                    false
                }
            }
            GamePhase::RaceOver { .. } => {
                if rising_a || rising_start {
                    self.advance_after_race();
                    true
                } else {
                    false
                }
            }
            GamePhase::CupOver { .. } => {
                if rising_a || rising_start {
                    self.reset_cup();
                    true
                } else {
                    false
                }
            }
            GamePhase::Countdown { .. } => false,
        }
    }

    fn countdown_stage(&self) -> u8 {
        match self.phase {
            GamePhase::Countdown { ticks_left } => {
                if ticks_left > COUNTDOWN_STEP_TICKS * 2 {
                    3
                } else if ticks_left > COUNTDOWN_STEP_TICKS {
                    2
                } else {
                    1
                }
            }
            GamePhase::Racing if self.go_banner_ticks > 0 => 4,
            _ => 0,
        }
    }
}

impl Default for BadgerZeroSession {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaSurfaceSource for BadgerZeroSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        let mut buf = [Color::rgb(0, 0, 0); 1];
        self.sample_row(surface_id, x, y, &mut buf);
        buf[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != BADGER_ZERO_SURFACE_ID || y >= SURFACE_HEIGHT {
            out.fill(Color::rgb(10, 14, 28));
            return;
        }
        match self.phase {
            GamePhase::Setup => sample_setup_row(
                x_start,
                y,
                out,
                self.cup_id,
                self.track_id,
                self.league,
                self.setup_focus,
                self.human_count,
                self.language,
            ),
            GamePhase::MachineSelect => sample_select_row(
                x_start,
                y,
                out,
                &self.select_slots,
                self.human_count,
                self.language,
            ),
            GamePhase::RaceOver { .. } => sample_results_row(
                x_start,
                y,
                out,
                &self.crafts,
                &self.ranks,
                false,
                self.language,
            ),
            GamePhase::CupOver { .. } => sample_results_row(
                x_start,
                y,
                out,
                &self.crafts,
                &self.ranks,
                true,
                self.language,
            ),
            GamePhase::Countdown { .. } | GamePhase::Racing | GamePhase::Paused => {
                let scene = RaceScene::new(
                    &self.track,
                    &self.crafts,
                    self.ranks,
                    self.tick,
                    self.countdown_stage(),
                    self.human_count,
                    self.phase == GamePhase::Paused,
                    &self.sprite_cache,
                );
                scene.sample_row(x_start, y, out);
            }
        }
    }
}

impl AudioSource for BadgerZeroSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerZeroSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let active = matches!(self.phase, GamePhase::Countdown { .. } | GamePhase::Racing);
        let steps = self.clock.collect_steps(now_ms, active);
        for _ in 0..steps {
            self.step_simulation();
        }
        if steps > 0 {
            TickEffect::MediaOnly
        } else {
            TickEffect::Idle
        }
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        if let AppInput::Gamepad(state) = input {
            return self.handle_gamepad(state);
        }

        // Global mute toggle (`M`)
        if matches!(input, AppInput::Char('m' | 'M')) {
            self.synth.toggle_mute();
            return true;
        }

        match self.phase {
            GamePhase::Setup => match input {
                AppInput::ArrowUp | AppInput::Char('w' | 'W') => {
                    self.handle_setup_nav(-1, false, true)
                }
                AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                    self.handle_setup_nav(1, false, true)
                }
                AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                    self.handle_setup_nav(-1, false, false)
                }
                AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                    self.handle_setup_nav(1, false, false)
                }
                AppInput::Enter | AppInput::Char(' ') => self.handle_setup_nav(0, true, false),
                _ => false,
            },
            GamePhase::MachineSelect => match input {
                AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                    self.handle_select_slot_input(0, -1, false, false, false)
                }
                AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                    self.handle_select_slot_input(0, 1, false, false, false)
                }
                AppInput::Enter | AppInput::Char(' ') => {
                    self.handle_select_slot_input(0, 0, true, false, false)
                }
                AppInput::Escape => self.handle_select_slot_input(0, 0, false, true, false),
                _ => false,
            },
            GamePhase::Racing => match input {
                AppInput::ArrowUp | AppInput::Char('w' | 'W' | ' ') => {
                    self.keyboard.cruise = true;
                    true
                }
                AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                    self.keyboard.brake_ticks = 6;
                    true
                }
                AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                    self.keyboard.steer = -1;
                    self.keyboard.steer_ticks = 5;
                    self.keyboard.cruise = true;
                    true
                }
                AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                    self.keyboard.steer = 1;
                    self.keyboard.steer_ticks = 5;
                    self.keyboard.cruise = true;
                    true
                }
                AppInput::Char('q' | 'Q') => {
                    self.keyboard.lean_left_ticks = 6;
                    true
                }
                AppInput::Char('e' | 'E') => {
                    self.keyboard.lean_right_ticks = 6;
                    true
                }
                AppInput::Char('b' | 'B') => {
                    self.keyboard.boost_pending = true;
                    true
                }
                AppInput::Char('x' | 'X') => {
                    self.keyboard.attack_pending = true;
                    true
                }
                AppInput::Char('p' | 'P') | AppInput::Escape => {
                    self.phase = GamePhase::Paused;
                    self.synth.set_racing_state(false, 0, false);
                    true
                }
                _ => false,
            },
            GamePhase::Paused => match input {
                AppInput::Char('p' | 'P' | ' ') | AppInput::Enter | AppInput::Escape => {
                    self.phase = GamePhase::Racing;
                    self.clock.suspend();
                    true
                }
                _ => false,
            },
            GamePhase::RaceOver { .. } => match input {
                AppInput::Enter | AppInput::Char(' ') => {
                    self.advance_after_race();
                    true
                }
                _ => false,
            },
            GamePhase::CupOver { .. } => match input {
                AppInput::Enter | AppInput::Char(' ') => {
                    self.reset_cup();
                    true
                }
                _ => false,
            },
            GamePhase::Countdown { .. } => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.clock.suspend();
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.sync_controllers(mask);
    }

    fn handle_confirm(&mut self) -> bool {
        self.handle_input(AppInput::Enter)
    }
}

fn assign_controllers(mask: u8) -> ([ControllerKind; MAX_RACERS], u8) {
    let mut controllers = [ControllerKind::Cpu; MAX_RACERS];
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

fn build_grid(
    track: &TrackMap,
    controllers: &[ControllerKind; MAX_RACERS],
    select_slots: &[PlayerSelectSlot; MAX_PLAYERS],
) -> [HoverCraft; MAX_RACERS] {
    core::array::from_fn(|slot| {
        let machine = if slot < MAX_PLAYERS {
            select_slots[slot].machine()
        } else {
            MachineKind::ALL[slot % MachineKind::ALL.len()]
        };
        HoverCraft::on_grid(slot as u8, controllers[slot], machine, track)
    })
}

fn decode_gamepad_drive(state: GamepadState, prev: GamepadState) -> RacerInput {
    let steer = if state.left() && !state.right() {
        -1
    } else if state.right() && !state.left() {
        1
    } else {
        0
    };
    let accelerate = state.button(BTN_B2) || state.button(BTN_R2) || state.up();
    let brake = state.button(BTN_B4) || state.button(BTN_L2) || state.down();
    let lean_left = state.button(BTN_L1);
    let lean_right = state.button(BTN_R1);
    let boost = state.button(BTN_B3) && !prev.button(BTN_B3);
    let side_attack = state.button(BTN_B1) && !prev.button(BTN_B1);
    RacerInput {
        steer,
        accelerate,
        brake,
        lean_left,
        lean_right,
        boost,
        side_attack,
    }
}
