//! Game session state machine, 4-player USB gamepad + keyboard input handling, item/hazard
//! simulation, Grand Prix cup progression, and [`ArcadeGame`] implementation for Badger Kart.

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GameHud, GamepadState, MediaSurfaceSource, TickEffect, UiFault,
    UiTree, UiTreeSource,
};

use crate::ai::WaypointDriver;
use crate::entity::{
    ControllerKind, Hazard, ItemKind, Kart, KartInput, LapEvent, RaceClass, RacePace, RacerLoadout,
    CUP_POINTS, MAX_HAZARDS, MAX_PLAYERS, MAX_RACERS,
};
use crate::math::LcgRng;
use crate::mode7::{FrameSpriteCache, RaceScene, BADGER_KART_SURFACE_ID};
use crate::select::{CharacterSelectScene, PlayerSelectSlot};
use crate::sound::{BadgerKartSynth, KartSfx};
use crate::track::{TrackId, TrackMap, MAX_ITEM_BOXES};
use crate::ui::BadgerKartUi;

/// Simulation step interval in milliseconds (~30 Hz fixed timestep).
pub const STEP_INTERVAL_MS: u64 = 33;

/// Desktop UI action IDs.
pub const ACTION_START_PAUSE: u16 = 1;
pub const ACTION_TRACK_NEXT: u16 = 2;
pub const ACTION_CLASS_NEXT: u16 = 3;
pub const ACTION_NEXT_RACE: u16 = 4;
pub const ACTION_RESET_CUP: u16 = 5;
pub const ACTION_TOGGLE_MUTE: u16 = 6;
pub const ACTION_SHOW_ITEMS: u16 = 7;
pub const ACTION_SHOW_CONTROLS: u16 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupRow {
    Track,
    Class,
    Items,
    Controls,
    Start,
}

impl SetupRow {
    const fn next(self) -> Self {
        match self {
            Self::Track => Self::Class,
            Self::Class => Self::Items,
            Self::Items => Self::Controls,
            Self::Controls => Self::Start,
            Self::Start => Self::Track,
        }
    }

    const fn prev(self) -> Self {
        match self {
            Self::Track => Self::Start,
            Self::Class => Self::Track,
            Self::Items => Self::Class,
            Self::Controls => Self::Items,
            Self::Start => Self::Controls,
        }
    }

    const fn index(self) -> u8 {
        match self {
            Self::Track => 0,
            Self::Class => 1,
            Self::Items => 2,
            Self::Controls => 3,
            Self::Start => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SetupNav {
    Up,
    Down,
    Left,
    Right,
    Confirm,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectNav {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Start,
    Back,
}

const ITEM_BOX_RESPAWN_TICKS: u16 = 150;
/// Pickup radius in world texels matching visual contact between the player kart
/// (~3.4 texels half-width) and an item box (~2.4 texels half-width at camera depth).
const ITEM_BOX_PICKUP_RADIUS_TEXELS: i32 = 6;
const COUNTDOWN_STEP_TICKS: u16 = 24;

// 1-indexed USB HID gamepad buttons matching the Hama / standard 12-button layout.
const BTN_B2: u8 = 2;
const BTN_B3: u8 = 3;
const BTN_B4: u8 = 4;
const BTN_L1: u8 = 5;
const BTN_R1: u8 = 6;
const BTN_L2: u8 = 7;
const BTN_R2: u8 = 8;
const BTN_B2_MASK: u16 = 1 << (BTN_B2 - 1);
const BTN_B3_MASK: u16 = 1 << (BTN_B3 - 1);
const BTN_B4_MASK: u16 = 1 << (BTN_B4 - 1);
const BTN_B9_MASK: u16 = 1 << 8;
const BTN_B10_MASK: u16 = 1 << 9;

/// High-level phase of a Badger Kart session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    Setup,
    CharacterSelect,
    Items,
    Controls,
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
    drift_ticks: u8,
    item_pending: bool,
}

impl KeyboardDriver {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn decay(&mut self) {
        if self.steer_ticks > 0 {
            self.steer_ticks -= 1;
            if self.steer_ticks == 0 {
                self.steer = 0;
            }
        }
        if self.brake_ticks > 0 {
            self.brake_ticks -= 1;
        }
        if self.drift_ticks > 0 {
            self.drift_ticks -= 1;
        }
    }

    fn sample_and_clear_item(&mut self) -> KartInput {
        let use_item = self.item_pending;
        self.item_pending = false;
        KartInput::new(
            self.steer,
            self.cruise && self.brake_ticks == 0,
            self.brake_ticks > 0,
            self.drift_ticks > 0,
            use_item,
        )
    }
}

#[derive(Clone, Copy)]
struct GamepadBank {
    connected_mask: u8,
    states: [GamepadState; MAX_PLAYERS],
    prev_buttons: [u16; MAX_PLAYERS],
}

impl GamepadBank {
    const fn new(connected_mask: u8) -> Self {
        Self {
            connected_mask,
            states: [GamepadState::new(0, 0, 0); MAX_PLAYERS],
            prev_buttons: [0; MAX_PLAYERS],
        }
    }

    fn assignments(&self) -> [ControllerKind; MAX_RACERS] {
        let mut out = [ControllerKind::Cpu; MAX_RACERS];
        let mut slot = 0usize;
        for pad in 0..MAX_PLAYERS {
            if (self.connected_mask & (1 << pad)) != 0 {
                out[slot] = ControllerKind::Gamepad(pad as u8);
                slot += 1;
            }
        }
        if slot == 0 {
            out[0] = ControllerKind::Keyboard;
        }
        out
    }

    /// Updates pad state and returns `(rising_dirs, rising_buttons)`.
    fn update(&mut self, state: GamepadState) -> (u8, u16) {
        let pad = usize::from(state.pad_id()) % MAX_PLAYERS;
        let rising_dirs = state.dirs() & !self.states[pad].dirs();
        let rising_btns = state.buttons() & !self.states[pad].buttons();
        self.states[pad] = state;
        (rising_dirs, rising_btns)
    }

    fn kart_input(&mut self, pad: usize) -> KartInput {
        let idx = pad % MAX_PLAYERS;
        let state = self.states[idx];
        let cur = state.buttons();
        let rising = GamepadState::new(state.pad_id(), 0, cur & !self.prev_buttons[idx]);
        self.prev_buttons[idx] = cur;

        let steer = if state.left() {
            -1
        } else if state.right() {
            1
        } else {
            0
        };
        KartInput::new(
            steer,
            state.button(BTN_R2),
            state.button(BTN_L2) || state.down(),
            state.button(BTN_L1),
            rising.button(BTN_R1),
        )
    }
}

#[derive(Clone, Copy, Default)]
struct RaceClock {
    tick: u32,
    last_ms: Option<u64>,
    accum_ms: u64,
}

impl RaceClock {
    fn suspend(&mut self) {
        self.last_ms = None;
    }

    fn collect_steps(&mut self, now_ms: u64, active: bool) -> u32 {
        let Some(prev) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return 0;
        };
        self.last_ms = Some(now_ms);
        if !active {
            return 0;
        }
        self.accum_ms = self
            .accum_ms
            .saturating_add(now_ms.saturating_sub(prev).min(120));
        let mut steps = 0u32;
        while self.accum_ms >= STEP_INTERVAL_MS {
            self.accum_ms -= STEP_INTERVAL_MS;
            self.tick = self.tick.wrapping_add(1);
            steps += 1;
        }
        steps
    }
}

/// Encapsulates official finish-line placement ordering and the multiplayer finish countdown
/// (30 seconds at 30 Hz once the first human racer crosses the finish line).
#[derive(Clone, Copy, Debug)]
struct FinishGate {
    next_place: u8,
    countdown_ticks: Option<u16>,
}

impl FinishGate {
    const COUNTDOWN_TICKS: u16 = 30 * 30;
    const TICKS_PER_SEC: u16 = 30;

    const fn new() -> Self {
        Self {
            next_place: 1,
            countdown_ticks: None,
        }
    }

    /// Assigns the next official placement to `kart` when it crosses the finish line.
    fn register_finish(&mut self, kart: &mut Kart) {
        if kart.finished() {
            return;
        }
        let place = self.next_place;
        self.next_place = self.next_place.saturating_add(1);
        kart.mark_finished(place);
    }

    const fn countdown_secs(&self) -> Option<u8> {
        match self.countdown_ticks {
            Some(ticks) if ticks > 0 => {
                Some(((ticks.saturating_add(Self::TICKS_PER_SEC - 1)) / Self::TICKS_PER_SEC) as u8)
            }
            _ => None,
        }
    }

    /// Advances the finish countdown by one tick and returns `true` when the race should conclude.
    fn concluded(&mut self, karts: &[Kart]) -> bool {
        let mut human_total = 0usize;
        let mut human_finished = 0usize;
        for kart in karts {
            if kart.controller().is_human() {
                human_total += 1;
                if kart.finished() {
                    human_finished += 1;
                }
            }
        }
        if human_total == 0 || human_finished >= human_total {
            self.countdown_ticks = None;
            return true;
        }
        if human_finished == 0 {
            return false;
        }
        let rem = match self.countdown_ticks {
            Some(ticks) => ticks.saturating_sub(1),
            None => Self::COUNTDOWN_TICKS,
        };
        if rem == 0 {
            self.countdown_ticks = None;
            true
        } else {
            self.countdown_ticks = Some(rem);
            false
        }
    }
}

/// Complete zero-heap, `#![no_std]` Badger Kart game session.
#[derive(Clone, Copy)]
pub struct BadgerKartSession {
    language: LanguageTag,
    phase: GamePhase,
    setup_focus: SetupRow,
    select_slots: [PlayerSelectSlot; MAX_PLAYERS],
    race_class: RaceClass,
    races_completed: u8,
    track: TrackMap,
    karts: [Kart; MAX_RACERS],
    hazards: [Option<Hazard>; MAX_HAZARDS],
    item_box_cooldowns: [u16; MAX_ITEM_BOXES],
    finish_gate: FinishGate,
    bump_sfx_cooldown: u8,
    lightning_flash_ticks: u8,
    celebration_ticks: u8,
    new_record_ticks: u8,
    race_ticks: u32,
    lap_start_ticks: u32,
    best_lap_ticks: [Option<u32>; 4],
    sprite_cache: FrameSpriteCache,
    pads: GamepadBank,
    keys: KeyboardDriver,
    clock: RaceClock,
    rng: LcgRng,
    synth: BadgerKartSynth,
}

impl Default for BadgerKartSession {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgerKartSession {
    /// Creates a new English session with 0 connected gamepads (P1 Keyboard + 7 CPU).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a new session with explicit language and connected USB gamepad bitmask (`bits 0..4`).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let pads = GamepadBank::new(connected_gamepads);
        let controllers = pads.assignments();
        let select_slots = core::array::from_fn(|i| {
            PlayerSelectSlot::new(i as u8, controllers[i], RacerLoadout::default_for_slot(i))
        });
        let karts = core::array::from_fn(|i| {
            let loadout = Self::slot_loadout(&select_slots, i);
            Kart::on_grid_with_loadout(i as u8, controllers[i], loadout, &track, 0)
        });
        let mut session = Self {
            language,
            phase: GamePhase::Setup,
            setup_focus: SetupRow::Track,
            select_slots,
            race_class: RaceClass::Cc100,
            races_completed: 0,
            track,
            karts,
            hazards: [None; MAX_HAZARDS],
            item_box_cooldowns: [0; MAX_ITEM_BOXES],
            finish_gate: FinishGate::new(),
            bump_sfx_cooldown: 0,
            lightning_flash_ticks: 0,
            celebration_ticks: 0,
            new_record_ticks: 0,
            race_ticks: 0,
            lap_start_ticks: 0,
            best_lap_ticks: [None; 4],
            sprite_cache: FrameSpriteCache::empty(),
            pads,
            keys: KeyboardDriver::default(),
            clock: RaceClock::default(),
            rng: LcgRng::new(0xBAD6_E747),
            synth: BadgerKartSynth::new(),
        };
        session.refresh_sprite_cache();
        session
    }

    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    pub fn set_language(&mut self, language: LanguageTag) {
        self.language = language;
    }

    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.phase
    }

    #[must_use]
    pub const fn setup_focus(&self) -> u8 {
        self.setup_focus.index()
    }

    #[must_use]
    pub const fn select_slots(&self) -> &[PlayerSelectSlot; MAX_PLAYERS] {
        &self.select_slots
    }

    /// Opens the per-player Character & Kart selection screen so each human player can choose
    /// their character and vehicle before the race begins.
    pub fn enter_character_select(&mut self) {
        for slot in &mut self.select_slots {
            slot.reset_for_selection();
        }
        self.phase = GamePhase::CharacterSelect;
        self.synth.update_engine(0, false, false);
    }

    #[must_use]
    pub fn all_players_ready(&self) -> bool {
        self.select_slots.iter().all(|s| s.is_ready())
    }

    #[must_use]
    pub const fn race_class(&self) -> RaceClass {
        self.race_class
    }

    #[must_use]
    pub const fn track(&self) -> &TrackMap {
        &self.track
    }

    #[must_use]
    pub const fn karts(&self) -> &[Kart; MAX_RACERS] {
        &self.karts
    }

    #[must_use]
    pub const fn sound_on(&self) -> bool {
        self.synth.toggle_state().is_on()
    }

    /// Best recorded P1 lap time in milliseconds for circuit `id`, if any lap has been completed.
    #[must_use]
    pub const fn best_lap_ms(&self, id: TrackId) -> Option<u32> {
        match self.best_lap_ticks[id.index()] {
            Some(ticks) => Some(ticks.saturating_mul(STEP_INTERVAL_MS as u32)),
            None => None,
        }
    }

    /// Elapsed time in milliseconds for the current race.
    #[must_use]
    pub const fn current_race_ms(&self) -> u32 {
        self.race_ticks.saturating_mul(STEP_INTERVAL_MS as u32)
    }

    /// Returns `true` when finish-line celebration (confetti + hype cheering) is active.
    #[must_use]
    pub const fn celebration_active(&self) -> bool {
        self.celebration_ticks > 0
            || matches!(
                self.phase,
                GamePhase::RaceOver { .. } | GamePhase::CupOver { .. }
            )
    }

    /// Number of human players currently assigned (`1..=4`).
    #[must_use]
    pub fn human_player_count(&self) -> u8 {
        self.karts
            .iter()
            .filter(|k| k.controller().is_human())
            .count() as u8
    }

    /// Returns 1-based live race placement (`1..=8`) for each kart slot `0..8`.
    #[must_use]
    pub fn live_ranks(&self) -> [u8; MAX_RACERS] {
        let mut progress = [0i32; MAX_RACERS];
        for (i, k) in self.karts.iter().enumerate() {
            progress[i] = k.race_progress();
        }
        let mut ranks = [1u8; MAX_RACERS];
        for i in 0..MAX_RACERS {
            let mut rank = 1u8;
            for j in 0..MAX_RACERS {
                if progress[j] > progress[i] || (progress[j] == progress[i] && j < i) {
                    rank += 1;
                }
            }
            ranks[i] = rank;
        }
        ranks
    }

    /// Builds the Desktop declarative [`UiTree`].
    pub fn ui_tree(&self) -> Result<UiTree, UiFault> {
        BadgerKartUi::new(self).ui_tree()
    }

    /// Selects a specific circuit and places karts on its starting grid.
    pub fn select_track(&mut self, id: TrackId) {
        self.track = TrackMap::generate(id);
        self.reset_grid(true);
    }

    /// Starts the current race with the 3-2-1-GO countdown.
    pub fn start_race(&mut self) {
        self.reset_grid(true);
        self.phase = GamePhase::Countdown {
            ticks_left: COUNTDOWN_STEP_TICKS * 3,
        };
        self.synth.play(KartSfx::CountdownBeep);
    }

    /// Immediately skips countdown into active racing (useful for previews & tests).
    pub fn start_racing_now(&mut self) {
        self.reset_grid(true);
        self.phase = GamePhase::Racing;
        self.keys.cruise = true;
    }

    /// Advances to the next circuit in the 4-race Grand Prix cup.
    pub fn advance_next_race(&mut self) {
        self.track = TrackMap::generate(self.track.id().next());
        self.reset_grid(true);
        self.phase = GamePhase::Countdown {
            ticks_left: COUNTDOWN_STEP_TICKS * 3,
        };
        self.synth.play(KartSfx::CountdownBeep);
    }

    /// Resets cup points and returns to Track 1 Setup.
    pub fn reset_cup(&mut self) {
        self.races_completed = 0;
        self.track = TrackMap::generate(TrackId::BadgerCircuit);
        self.reset_grid(false);
        self.phase = GamePhase::Setup;
    }

    /// Executes a Desktop toolbar action button.
    pub fn handle_action(&mut self, action_id: u16) -> bool {
        match action_id {
            ACTION_START_PAUSE => match self.phase {
                GamePhase::Setup | GamePhase::Items | GamePhase::Controls => {
                    self.enter_character_select();
                    true
                }
                GamePhase::CharacterSelect => {
                    if self.all_players_ready() {
                        self.start_race();
                        true
                    } else {
                        false
                    }
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Racing;
                    true
                }
                GamePhase::Countdown { .. } | GamePhase::Racing => {
                    self.phase = GamePhase::Paused;
                    self.synth.update_engine(0, false, false);
                    true
                }
                _ => false,
            },
            ACTION_TRACK_NEXT => {
                self.select_track(self.track.id().next());
                true
            }
            ACTION_CLASS_NEXT => {
                self.race_class = self.race_class.next();
                true
            }
            ACTION_NEXT_RACE => {
                self.advance_next_race();
                true
            }
            ACTION_RESET_CUP => {
                self.reset_cup();
                true
            }
            ACTION_TOGGLE_MUTE => {
                self.synth.toggle_mute();
                true
            }
            ACTION_SHOW_ITEMS => self.toggle_info_phase(GamePhase::Items),
            ACTION_SHOW_CONTROLS => self.toggle_info_phase(GamePhase::Controls),
            _ => false,
        }
    }

    fn build_scene_uncached(&self) -> RaceScene<'_> {
        let celebration = if matches!(
            self.phase,
            GamePhase::RaceOver { .. } | GamePhase::CupOver { .. }
        ) {
            self.celebration_ticks.max(1)
        } else {
            self.celebration_ticks
        };
        RaceScene::new(
            &self.track,
            &self.karts,
            self.live_ranks(),
            &self.hazards,
            &self.item_box_cooldowns,
            self.clock.tick,
            self.countdown_stage(),
            self.human_player_count(),
        )
        .with_lightning_flash(self.lightning_flash_ticks)
        .with_celebration(celebration)
        .with_new_record(self.new_record_ticks)
        .with_finish_countdown(self.finish_gate.countdown_secs())
    }

    fn scene(&self) -> RaceScene<'_> {
        self.build_scene_uncached()
            .with_sprite_cache(&self.sprite_cache)
    }

    fn refresh_sprite_cache(&mut self) {
        self.sprite_cache = self.build_scene_uncached().build_sprite_cache();
    }

    fn slot_loadout(select_slots: &[PlayerSelectSlot; MAX_PLAYERS], slot: usize) -> RacerLoadout {
        select_slots
            .get(slot)
            .map_or_else(|| RacerLoadout::default_for_slot(slot), |s| s.loadout())
    }

    fn reset_grid(&mut self, keep_cup_points: bool) {
        let controllers = self.pads.assignments();
        for (idx, kart) in self.karts.iter_mut().enumerate() {
            let pts = if keep_cup_points {
                kart.cup_points()
            } else {
                0
            };
            let loadout = Self::slot_loadout(&self.select_slots, idx);
            *kart =
                Kart::on_grid_with_loadout(idx as u8, controllers[idx], loadout, &self.track, pts);
        }
        self.hazards = [None; MAX_HAZARDS];
        self.item_box_cooldowns = [0; MAX_ITEM_BOXES];
        self.finish_gate = FinishGate::new();
        self.lightning_flash_ticks = 0;
        self.celebration_ticks = 0;
        self.new_record_ticks = 0;
        self.race_ticks = 0;
        self.lap_start_ticks = 0;
        self.keys.reset();
        self.synth.set_track(self.track.id());
        self.refresh_sprite_cache();
    }

    fn step_simulation(&mut self) {
        match self.phase {
            GamePhase::Countdown { ticks_left } => {
                if ticks_left <= 1 {
                    self.phase = GamePhase::Racing;
                    self.keys.cruise = true;
                    self.synth.play(KartSfx::CountdownGo);
                } else {
                    let next = ticks_left - 1;
                    if next == COUNTDOWN_STEP_TICKS * 2 || next == COUNTDOWN_STEP_TICKS {
                        self.synth.play(KartSfx::CountdownBeep);
                    }
                    self.phase = GamePhase::Countdown { ticks_left: next };
                }
                self.synth.update_engine(120, false, false);
                return;
            }
            GamePhase::Racing => {}
            _ => {
                self.synth.update_engine(0, false, false);
                return;
            }
        }

        self.keys.decay();
        self.race_ticks = self.race_ticks.saturating_add(1);
        self.bump_sfx_cooldown = self.bump_sfx_cooldown.saturating_sub(1);
        self.lightning_flash_ticks = self.lightning_flash_ticks.saturating_sub(1);
        self.celebration_ticks = self.celebration_ticks.saturating_sub(1);
        self.new_record_ticks = self.new_record_ticks.saturating_sub(1);
        for cd in &mut self.item_box_cooldowns {
            *cd = cd.saturating_sub(1);
        }

        let snapshot = self.karts;
        for kart in &mut self.karts {
            kart.update_drafting(&snapshot);
        }

        let cpu = WaypointDriver::new(&self.karts, &self.hazards, &self.track, self.clock.tick);
        let mut inputs = [KartInput::default(); MAX_RACERS];
        let mut paces = [RacePace::STANDARD; MAX_RACERS];
        for (slot, inp) in inputs.iter_mut().enumerate() {
            if self.karts[slot].finished() {
                paces[slot] = RacePace::STANDARD;
                *inp = cpu.drive(slot);
                continue;
            }
            *inp = match self.karts[slot].controller() {
                ControllerKind::Gamepad(pad) => self.pads.kart_input(usize::from(pad)),
                ControllerKind::Keyboard => self.keys.sample_and_clear_item(),
                ControllerKind::Cpu => {
                    paces[slot] = cpu.pace(slot);
                    cpu.drive(slot)
                }
            };
        }

        for (slot, &inp) in inputs.iter().enumerate() {
            if !self.karts[slot].finished()
                && inp.use_item()
                && self.karts[slot].held_item() != ItemKind::None
            {
                self.fire_item(slot);
            }
            let ev = self.karts[slot].step(inp, &self.track, self.race_class, paces[slot]);
            if slot == 0 {
                if ev.hopped {
                    self.synth.play(KartSfx::Hop);
                }
                if ev.mini_turbo || ev.boost_pad {
                    self.synth.play(KartSfx::Boost);
                }
            }
            match ev.lap_event {
                LapEvent::None => {}
                LapEvent::LapCompleted => {
                    if slot == 0 {
                        self.synth.play(KartSfx::LapFanfare);
                        self.record_p1_lap_time();
                        self.celebration_ticks = 90;
                    }
                }
                LapEvent::CrossedFinish => {
                    self.finish_gate.register_finish(&mut self.karts[slot]);
                    if self.karts[slot].controller().is_human() {
                        self.synth.play(KartSfx::FinishFanfare);
                        self.celebration_ticks = 90;
                        if slot == 0 {
                            self.record_p1_lap_time();
                        }
                    }
                }
            }
        }

        self.resolve_kart_bumps();
        self.collect_item_boxes();
        self.step_hazards();
        self.refresh_sprite_cache();

        self.synth.update_engine(
            self.karts[0].speed_q8(),
            self.karts[0].drifting() != 0,
            true,
        );

        if self.finish_gate.concluded(&self.karts) {
            self.conclude_race();
        }
    }

    fn record_p1_lap_time(&mut self) {
        let lap_ticks = self.race_ticks.saturating_sub(self.lap_start_ticks).max(1);
        self.lap_start_ticks = self.race_ticks;
        let idx = self.track.id().index();
        let is_record = match self.best_lap_ticks[idx] {
            Some(prev) => lap_ticks < prev,
            None => true,
        };
        if is_record {
            self.best_lap_ticks[idx] = Some(lap_ticks);
            self.new_record_ticks = 75;
        }
    }

    fn resolve_kart_bumps(&mut self) {
        let mut p0_bumped = false;
        for i in 0..MAX_RACERS {
            let (left, right) = self.karts.split_at_mut(i + 1);
            for other in right {
                if left[i].resolve_bump_with(other, &self.track) && i == 0 {
                    p0_bumped = true;
                }
            }
        }
        if p0_bumped && self.bump_sfx_cooldown == 0 {
            self.synth.play(KartSfx::Bump);
            self.bump_sfx_cooldown = 10;
        }
    }

    fn collect_item_boxes(&mut self) {
        let ranks = self.live_ranks();
        for slot in 0..MAX_RACERS {
            if self.karts[slot].held_item() != ItemKind::None {
                continue;
            }
            let kx = self.karts[slot].x_texel();
            let ky = self.karts[slot].y_texel();
            for (b_idx, spawn) in self.track.item_boxes().iter().enumerate() {
                if self.item_box_cooldowns[b_idx] > 0 {
                    continue;
                }
                let dx = kx - spawn.x;
                let dy = ky - spawn.y;
                if dx * dx + dy * dy
                    <= ITEM_BOX_PICKUP_RADIUS_TEXELS * ITEM_BOX_PICKUP_RADIUS_TEXELS
                {
                    self.item_box_cooldowns[b_idx] = ITEM_BOX_RESPAWN_TICKS;
                    let item = self.roll_item_for_rank(ranks[slot]);
                    self.karts[slot].collect_item(item);
                    if slot == 0 {
                        self.synth.play(KartSfx::ItemPickup);
                    }
                    break;
                }
            }
        }
    }

    fn fire_item(&mut self, slot: usize) {
        let local_sfx = match self.karts[slot].consume_item() {
            ItemKind::None => return,
            ItemKind::TurboBerry => {
                self.karts[slot].trigger_boost(36);
                Some(KartSfx::Boost)
            }
            ItemKind::Banana => {
                self.spawn_hazard(Hazard::dropped_banana(&self.karts[slot]));
                Some(KartSfx::ItemFire)
            }
            ItemKind::BadgerShell => {
                self.spawn_hazard(Hazard::fired_shell(&self.karts[slot]));
                Some(KartSfx::ItemFire)
            }
            ItemKind::RedShell => {
                self.spawn_hazard(Hazard::fired_red_shell(&self.karts[slot]));
                Some(KartSfx::ItemFire)
            }
            ItemKind::SuperStar => {
                self.karts[slot].trigger_star(180);
                Some(KartSfx::StarPower)
            }
            ItemKind::Lightning => {
                self.lightning_flash_ticks = 12;
                for (other_idx, kart) in self.karts.iter_mut().enumerate() {
                    if other_idx != slot {
                        kart.trigger_lightning_hit(150);
                    }
                }
                self.synth.play(KartSfx::Lightning);
                None
            }
            ItemKind::Feather => {
                self.karts[slot].trigger_feather_jump();
                Some(KartSfx::FeatherJump)
            }
            ItemKind::Ghost => {
                self.karts[slot].trigger_ghost(150);
                if let Some(victim) = self.nearest_rival_matching(
                    self.karts[slot].x_texel(),
                    self.karts[slot].y_texel(),
                    slot,
                    |k| k.held_item() != ItemKind::None,
                ) {
                    let stolen = self.karts[victim].consume_item();
                    self.karts[slot].collect_item(stolen);
                }
                Some(KartSfx::GhostSteal)
            }
        };
        if slot == 0 {
            if let Some(sfx) = local_sfx {
                self.synth.play(sfx);
            }
        }
    }

    fn nearest_rival_matching(
        &self,
        origin_x: i32,
        origin_y: i32,
        exclude_slot: usize,
        matches: impl Fn(&Kart) -> bool,
    ) -> Option<usize> {
        let mut best_slot = None;
        let mut best_dist_sq = i32::MAX;
        for (idx, kart) in self.karts.iter().enumerate() {
            if idx == exclude_slot || kart.is_ghost() || !matches(kart) {
                continue;
            }
            let dx = kart.x_texel() - origin_x;
            let dy = kart.y_texel() - origin_y;
            let dist_sq = dx * dx + dy * dy;
            if dist_sq < best_dist_sq {
                best_dist_sq = dist_sq;
                best_slot = Some(idx);
            }
        }
        best_slot
    }

    fn spawn_hazard(&mut self, hazard: Hazard) {
        if let Some(slot) = self.hazards.iter_mut().find(|h| h.is_none()) {
            *slot = Some(hazard);
        } else {
            self.hazards[0] = Some(hazard);
        }
    }

    fn step_hazards(&mut self) {
        for idx in 0..MAX_HAZARDS {
            let Some(mut h) = self.hazards[idx] else {
                continue;
            };
            if h.is_homing() {
                if let Some(target_idx) = self.nearest_rival_matching(
                    h.x_texel(),
                    h.y_texel(),
                    usize::from(h.owner()),
                    |k| h.is_ahead(k.x_texel(), k.y_texel()),
                ) {
                    let target = &self.karts[target_idx];
                    h.steer_homing(target.x_texel(), target.y_texel());
                }
            }
            if !h.advance(&self.track) {
                self.hazards[idx] = None;
                continue;
            }
            for (k_idx, kart) in self.karts.iter_mut().enumerate() {
                if h.hits(kart) {
                    if !kart.is_starred() {
                        kart.trigger_spinout();
                        if k_idx == 0 {
                            self.synth.play(KartSfx::Spinout);
                        }
                    }
                    h = h.flung_by(kart);
                    break;
                }
            }
            self.hazards[idx] = Some(h);
        }
    }

    fn roll_item_for_rank(&mut self, rank: u8) -> ItemKind {
        const TABLES: [&[(u32, ItemKind)]; 4] = [
            // 1st: defensive items + occasional feather/boost
            &[
                (42, ItemKind::Banana),
                (70, ItemKind::BadgerShell),
                (86, ItemKind::Feather),
                (100, ItemKind::TurboBerry),
            ],
            // 2nd–3rd: balanced offense & utility
            &[
                (24, ItemKind::RedShell),
                (46, ItemKind::TurboBerry),
                (64, ItemKind::BadgerShell),
                (78, ItemKind::Banana),
                (90, ItemKind::Feather),
                (100, ItemKind::Ghost),
            ],
            // 4th–5th: strong catch-up items
            &[
                (24, ItemKind::RedShell),
                (44, ItemKind::TurboBerry),
                (60, ItemKind::Ghost),
                (74, ItemKind::SuperStar),
                (86, ItemKind::Feather),
                (94, ItemKind::BadgerShell),
                (100, ItemKind::Lightning),
            ],
            // 6th–8th: classic Super Mario Kart comeback power-ups
            &[
                (26, ItemKind::SuperStar),
                (46, ItemKind::Lightning),
                (66, ItemKind::RedShell),
                (84, ItemKind::TurboBerry),
                (94, ItemKind::Ghost),
                (100, ItemKind::Feather),
            ],
        ];
        let tier = usize::from(rank / 2).min(TABLES.len() - 1);
        let table = TABLES[tier];
        let roll = self.rng.next_bounded(100);
        for &(cutoff, item) in table {
            if roll < cutoff {
                return item;
            }
        }
        ItemKind::TurboBerry
    }

    fn conclude_race(&mut self) {
        let ranks = self.live_ranks();
        let mut winner = 0u8;
        for (slot, &rank) in ranks.iter().enumerate() {
            let pts = CUP_POINTS[usize::from(rank.saturating_sub(1)).min(MAX_RACERS - 1)];
            self.karts[slot].award_cup_points(pts);
            if rank == 1 {
                winner = slot as u8;
            }
        }
        self.races_completed = self.races_completed.saturating_add(1);
        self.synth.play(KartSfx::FinishFanfare);

        if self.races_completed >= 4 {
            let mut champ = 0usize;
            for i in 1..MAX_RACERS {
                if self.karts[i].cup_points() > self.karts[champ].cup_points() {
                    champ = i;
                }
            }
            self.phase = GamePhase::CupOver {
                champion: champ as u8,
            };
        } else {
            self.phase = GamePhase::RaceOver { winner };
        }
    }

    fn countdown_stage(&self) -> u8 {
        match self.phase {
            GamePhase::Countdown { ticks_left } => {
                if ticks_left > COUNTDOWN_STEP_TICKS * 2 {
                    1
                } else if ticks_left > COUNTDOWN_STEP_TICKS {
                    2
                } else {
                    3
                }
            }
            GamePhase::Racing if self.clock.tick < 20 => 4,
            _ => 0,
        }
    }

    fn enter_setup(&mut self) {
        self.phase = GamePhase::Setup;
        self.synth.update_engine(0, false, false);
    }

    fn toggle_info_phase(&mut self, target: GamePhase) -> bool {
        if self.phase == target {
            self.phase = GamePhase::Setup;
        } else {
            self.synth.update_engine(0, false, false);
            self.phase = target;
        }
        true
    }

    fn handle_setup_nav(&mut self, nav: SetupNav) -> bool {
        match nav {
            SetupNav::Up => {
                self.setup_focus = self.setup_focus.prev();
                true
            }
            SetupNav::Down => {
                self.setup_focus = self.setup_focus.next();
                true
            }
            SetupNav::Left | SetupNav::Right => {
                let forward = nav == SetupNav::Right;
                match self.setup_focus {
                    SetupRow::Track => {
                        let next = if forward {
                            self.track.id().next()
                        } else {
                            self.track.id().prev()
                        };
                        self.select_track(next);
                        true
                    }
                    SetupRow::Class => {
                        self.race_class = if forward {
                            self.race_class.next()
                        } else {
                            self.race_class.prev()
                        };
                        true
                    }
                    SetupRow::Items | SetupRow::Controls | SetupRow::Start => false,
                }
            }
            SetupNav::Confirm => match self.setup_focus {
                SetupRow::Items => {
                    self.phase = GamePhase::Items;
                    true
                }
                SetupRow::Controls => {
                    self.phase = GamePhase::Controls;
                    true
                }
                SetupRow::Start => {
                    self.enter_character_select();
                    true
                }
                SetupRow::Track | SetupRow::Class => false,
            },
        }
    }

    fn slot_for_gamepad(&self, pad_id: u8) -> Option<usize> {
        let target = ControllerKind::Gamepad(pad_id % MAX_PLAYERS as u8);
        self.select_slots
            .iter()
            .position(|slot| slot.controller() == target)
    }

    fn slot_for_keyboard(&self) -> Option<usize> {
        self.select_slots
            .iter()
            .position(|slot| slot.controller() == ControllerKind::Keyboard)
    }

    fn handle_select_slot_nav(&mut self, slot_idx: usize, nav: SelectNav) -> bool {
        let changed = match nav {
            SelectNav::Up => self.select_slots[slot_idx].move_focus(false),
            SelectNav::Down => self.select_slots[slot_idx].move_focus(true),
            SelectNav::Left => self.select_slots[slot_idx].cycle_focused(false),
            SelectNav::Right => self.select_slots[slot_idx].cycle_focused(true),
            SelectNav::Confirm => self.select_slots[slot_idx].confirm(),
            SelectNav::Start => self.select_slots[slot_idx].lock_ready(),
            SelectNav::Back => {
                if self.select_slots[slot_idx].unlock_ready() {
                    true
                } else {
                    self.enter_setup();
                    return true;
                }
            }
        };
        if !changed {
            return false;
        }
        self.karts[slot_idx].set_loadout(self.select_slots[slot_idx].loadout());
        if self.all_players_ready() {
            self.start_race();
        } else if matches!(nav, SelectNav::Left | SelectNav::Right) {
            self.synth.play(KartSfx::Hop);
        } else if matches!(nav, SelectNav::Confirm | SelectNav::Start)
            && self.select_slots[slot_idx].is_ready()
        {
            self.synth.play(KartSfx::ItemPickup);
        }
        true
    }
}

impl MediaSurfaceSource for BadgerKartSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_KART_SURFACE_ID {
            return Color::rgb(12, 16, 28);
        }
        if self.phase == GamePhase::CharacterSelect {
            return CharacterSelectScene::new(
                &self.select_slots,
                self.human_player_count(),
                self.language,
            )
            .sample_pixel(x, y);
        }
        self.scene().sample_pixel(x, y)
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != BADGER_KART_SURFACE_ID {
            out.fill(Color::rgb(12, 16, 28));
            return;
        }
        if self.phase == GamePhase::CharacterSelect {
            CharacterSelectScene::new(&self.select_slots, self.human_player_count(), self.language)
                .sample_row(x_start, y, out);
            return;
        }
        self.scene().sample_row(x_start, y, out);
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id == BADGER_KART_SURFACE_ID {
            Some(BadgerKartUi::new(self).game_hud())
        } else {
            None
        }
    }
}

impl AudioSource for BadgerKartSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerKartSession {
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
        match input {
            AppInput::Action(action_id) => self.handle_action(action_id),
            AppInput::Gamepad(state) => {
                let (rising_dirs, rising_btns) = self.pads.update(state);
                if (rising_btns & BTN_B9_MASK) != 0 {
                    self.enter_setup();
                    return true;
                }
                if (rising_btns & BTN_B10_MASK) != 0 {
                    return match self.phase {
                        GamePhase::Setup => self.handle_setup_nav(SetupNav::Confirm),
                        GamePhase::CharacterSelect => {
                            self.slot_for_gamepad(state.pad_id()).is_some_and(|slot| {
                                self.handle_select_slot_nav(slot, SelectNav::Start)
                            })
                        }
                        GamePhase::Items | GamePhase::Controls => {
                            self.phase = GamePhase::Setup;
                            true
                        }
                        GamePhase::Paused => {
                            self.phase = GamePhase::Racing;
                            true
                        }
                        GamePhase::Countdown { .. } | GamePhase::Racing => {
                            self.phase = GamePhase::Paused;
                            true
                        }
                        GamePhase::RaceOver { .. } => {
                            self.advance_next_race();
                            true
                        }
                        GamePhase::CupOver { .. } => {
                            self.reset_cup();
                            true
                        }
                    };
                }
                match self.phase {
                    GamePhase::Setup => {
                        let nav = if (rising_dirs & GamepadState::DIR_UP) != 0 {
                            Some(SetupNav::Up)
                        } else if (rising_dirs & GamepadState::DIR_DOWN) != 0 {
                            Some(SetupNav::Down)
                        } else if (rising_dirs & GamepadState::DIR_LEFT) != 0 {
                            Some(SetupNav::Left)
                        } else if (rising_dirs & GamepadState::DIR_RIGHT) != 0 {
                            Some(SetupNav::Right)
                        } else if (rising_btns & BTN_B3_MASK) != 0 {
                            Some(SetupNav::Confirm)
                        } else {
                            None
                        };
                        nav.is_some_and(|n| self.handle_setup_nav(n))
                    }
                    GamePhase::CharacterSelect => {
                        let nav = if (rising_dirs & GamepadState::DIR_UP) != 0 {
                            Some(SelectNav::Up)
                        } else if (rising_dirs & GamepadState::DIR_DOWN) != 0 {
                            Some(SelectNav::Down)
                        } else if (rising_dirs & GamepadState::DIR_LEFT) != 0 {
                            Some(SelectNav::Left)
                        } else if (rising_dirs & GamepadState::DIR_RIGHT) != 0 {
                            Some(SelectNav::Right)
                        } else if (rising_btns & BTN_B3_MASK) != 0 {
                            Some(SelectNav::Confirm)
                        } else if (rising_btns & BTN_B2_MASK) != 0 {
                            Some(SelectNav::Back)
                        } else {
                            None
                        };
                        let Some(slot) = self.slot_for_gamepad(state.pad_id()) else {
                            return false;
                        };
                        nav.is_some_and(|n| self.handle_select_slot_nav(slot, n))
                    }
                    GamePhase::Items | GamePhase::Controls
                        if (rising_btns & (BTN_B2_MASK | BTN_B3_MASK | BTN_B4_MASK)) != 0 =>
                    {
                        self.phase = GamePhase::Setup;
                        true
                    }
                    GamePhase::Items | GamePhase::Controls => false,
                    GamePhase::RaceOver { .. } if (rising_btns & BTN_B3_MASK) != 0 => {
                        self.advance_next_race();
                        true
                    }
                    GamePhase::CupOver { .. } if (rising_btns & BTN_B3_MASK) != 0 => {
                        self.reset_cup();
                        true
                    }
                    _ => true,
                }
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Up),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Up)
                }
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.cruise = true;
                    self.keys.brake_ticks = 0;
                    true
                }
                _ => false,
            },
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Down),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Down)
                }
                GamePhase::Racing => {
                    self.keys.cruise = false;
                    self.keys.brake_ticks = 8;
                    true
                }
                _ => false,
            },
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Left),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Left)
                }
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.steer = -1;
                    self.keys.steer_ticks = 6;
                    true
                }
                _ => false,
            },
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Right),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Right)
                }
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.steer = 1;
                    self.keys.steer_ticks = 6;
                    true
                }
                _ => false,
            },
            AppInput::Char(' ') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Confirm),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Confirm)
                }
                GamePhase::Items | GamePhase::Controls => {
                    self.phase = GamePhase::Setup;
                    true
                }
                GamePhase::RaceOver { .. } => {
                    self.advance_next_race();
                    true
                }
                GamePhase::CupOver { .. } => {
                    self.reset_cup();
                    true
                }
                GamePhase::Racing => {
                    self.keys.drift_ticks = 10;
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Racing;
                    true
                }
                GamePhase::Countdown { .. } => false,
            },
            AppInput::Char('e' | 'E' | 'x' | 'X') => {
                if self.phase == GamePhase::Racing {
                    self.keys.item_pending = true;
                    true
                } else {
                    false
                }
            }
            AppInput::Enter => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(SetupNav::Confirm),
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Confirm)
                }
                GamePhase::Items | GamePhase::Controls => {
                    self.phase = GamePhase::Setup;
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Racing;
                    true
                }
                GamePhase::Countdown { .. } | GamePhase::Racing => {
                    self.phase = GamePhase::Paused;
                    true
                }
                GamePhase::RaceOver { .. } => {
                    self.advance_next_race();
                    true
                }
                GamePhase::CupOver { .. } => {
                    self.reset_cup();
                    true
                }
            },
            AppInput::Escape | AppInput::Backspace => match self.phase {
                GamePhase::Items | GamePhase::Controls => {
                    self.phase = GamePhase::Setup;
                    true
                }
                GamePhase::CharacterSelect => {
                    let slot = self.slot_for_keyboard().unwrap_or(0);
                    self.handle_select_slot_nav(slot, SelectNav::Back)
                }
                _ => false,
            },
            AppInput::Char('p' | 'P') => match self.phase {
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.phase = GamePhase::Paused;
                    true
                }
                GamePhase::Paused => {
                    self.phase = GamePhase::Racing;
                    true
                }
                _ => false,
            },
            AppInput::Char('r' | 'R') => {
                self.enter_setup();
                true
            }
            AppInput::Char('m' | 'M') => {
                self.synth.toggle_mute();
                true
            }
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.clock.suspend();
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        if self.pads.connected_mask != mask {
            self.pads.connected_mask = mask;
            let controllers = self.pads.assignments();
            for (idx, kart) in self.karts.iter_mut().enumerate() {
                kart.reassign_controller(controllers[idx]);
                if let Some(slot) = self.select_slots.get_mut(idx) {
                    slot.sync_controller(controllers[idx]);
                }
            }
            self.refresh_sprite_cache();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::HazardKind;
    use crate::math::POS_SHIFT;

    fn move_kart_to(kart: &mut Kart, target_x: i32, target_y: i32) {
        let dx_q8 = (target_x << POS_SHIFT) - kart.x_q8();
        let dy_q8 = (target_y << POS_SHIFT) - kart.y_q8();
        kart.apply_bump(dx_q8, dy_q8);
    }

    #[test]
    fn item_box_is_only_collected_on_visual_contact() {
        let mut game = BadgerKartSession::new();
        let spawn = game.track.item_boxes()[0];

        // 10 texels away: still clearly in front of the kart on screen, must not collect.
        move_kart_to(&mut game.karts[0], spawn.x + 10, spawn.y);
        game.collect_item_boxes();
        assert_eq!(game.karts[0].held_item(), ItemKind::None);
        assert_eq!(game.item_box_cooldowns[0], 0);

        // Just outside the pickup radius: still must not collect.
        move_kart_to(
            &mut game.karts[0],
            spawn.x + ITEM_BOX_PICKUP_RADIUS_TEXELS + 1,
            spawn.y,
        );
        game.collect_item_boxes();
        assert_eq!(game.karts[0].held_item(), ItemKind::None);
        assert_eq!(game.item_box_cooldowns[0], 0);

        // Within visual contact radius: collects the item box and starts its respawn cooldown.
        move_kart_to(
            &mut game.karts[0],
            spawn.x + ITEM_BOX_PICKUP_RADIUS_TEXELS,
            spawn.y,
        );
        game.collect_item_boxes();
        assert_ne!(game.karts[0].held_item(), ItemKind::None);
        assert_eq!(game.item_box_cooldowns[0], ITEM_BOX_RESPAWN_TICKS);
    }

    #[test]
    fn red_shell_homes_onto_rival_and_spins_them_out() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        // Place rival 1 offset ahead and to the side of player 0 so a straight shell would miss.
        let p0x = game.karts[0].x_texel();
        let p0y = game.karts[0].y_texel();
        move_kart_to(&mut game.karts[1], p0x + 42, p0y - 18);
        // Move other karts far away so rival 1 is the nearest target.
        for (idx, kart) in game.karts.iter_mut().enumerate().skip(2) {
            move_kart_to(kart, p0x - 200 - (idx as i32) * 10, p0y - 200);
        }

        game.karts[0].collect_item(ItemKind::RedShell);
        game.fire_item(0);
        assert_eq!(game.karts[0].held_item(), ItemKind::None);
        assert!(game
            .hazards
            .iter()
            .flatten()
            .any(|h| h.kind() == HazardKind::RedShell));

        for _ in 0..40 {
            game.step_hazards();
            if game.karts[1].spin_ticks() > 0 {
                break;
            }
        }
        assert!(
            game.karts[1].spin_ticks() > 0,
            "homing red shell must steer into and spin out rival 1"
        );
    }

    #[test]
    fn super_star_grants_invincibility_and_knocks_out_rivals_on_bump() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        game.karts[0].collect_item(ItemKind::SuperStar);
        game.fire_item(0);
        assert!(game.karts[0].is_starred());

        // Bumping into rival 1 while starred must spin out rival 1 and leave player 0 intact.
        let p0x = game.karts[0].x_texel();
        let p0y = game.karts[0].y_texel();
        move_kart_to(&mut game.karts[1], p0x + 6, p0y);
        game.resolve_kart_bumps();
        assert_eq!(game.karts[0].spin_ticks(), 0);
        assert!(
            game.karts[1].spin_ticks() > 0,
            "starred kart must spin out rival on contact"
        );

        // Starred kart must fling away an armed banana hazard without spinning out.
        let mut banana = Hazard::dropped_banana(&game.karts[1]);
        while !banana.is_active() {
            assert!(banana.advance(&game.track));
        }
        let hx = banana.x_texel();
        let hy = banana.y_texel();
        game.hazards[0] = Some(banana);
        move_kart_to(&mut game.karts[0], hx, hy);
        game.step_hazards();
        assert!(
            game.hazards[0].is_some_and(|h| !h.is_active() && !h.blocks_road()),
            "starred kart must knock active banana into harmless flung state"
        );
        assert_eq!(game.karts[0].spin_ticks(), 0);
        for _ in 0..20 {
            game.step_hazards();
        }
        assert!(
            game.hazards[0].is_none(),
            "flung banana must despawn after its tumble animation"
        );
    }

    #[test]
    fn lightning_shrinks_and_spins_out_rivals_while_sparing_user_and_starred() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        game.karts[2].trigger_star(90);
        game.karts[0].collect_item(ItemKind::Lightning);
        game.fire_item(0);

        assert!(game.lightning_flash_ticks > 0);
        assert!(!game.karts[0].is_shrunk());
        assert_eq!(game.karts[0].spin_ticks(), 0);

        assert!(game.karts[1].is_shrunk());
        assert!(game.karts[1].spin_ticks() > 0);

        // Starred kart 2 must be immune to Lightning.
        assert!(!game.karts[2].is_shrunk());
        assert_eq!(game.karts[2].spin_ticks(), 0);

        assert!(game.karts[3].is_shrunk());
        assert!(game.karts[3].spin_ticks() > 0);
    }

    #[test]
    fn feather_super_jump_leaps_cleanly_over_hazards() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        game.karts[0].collect_item(ItemKind::Feather);
        game.fire_item(0);

        // Advance 3 ticks so the kart climbs well above the hazard-clear altitude.
        for _ in 0..3 {
            game.karts[0].step(
                KartInput::new(0, true, false, false, false),
                &game.track,
                game.race_class,
                RacePace::STANDARD,
            );
        }
        assert!(
            game.karts[0].hop_z() >= 18,
            "feather jump must lift kart above normal hop height, got {}",
            game.karts[0].hop_z()
        );

        let mut banana = Hazard::dropped_banana(&game.karts[1]);
        while !banana.is_active() {
            assert!(banana.advance(&game.track));
        }
        move_kart_to(&mut game.karts[0], banana.x_texel(), banana.y_texel());
        assert!(
            !banana.hits(&game.karts[0]),
            "airborne feather-jumping kart must leap over ground hazards"
        );

        let rx = game.karts[1].x_texel();
        let ry = game.karts[1].y_texel();
        move_kart_to(&mut game.karts[0], rx, ry);
        let (left, right) = game.karts.split_at_mut(1);
        assert!(
            !left[0].resolve_bump_with(&mut right[0], &game.track),
            "airborne feather-jumping kart must clear grounded karts"
        );
    }

    #[test]
    fn spinout_clears_boost_and_red_shell_only_tracks_rivals_ahead() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        game.karts[0].trigger_boost(30);
        assert!(game.karts[0].boost_ticks() > 0);
        game.karts[0].trigger_spinout();
        assert_eq!(
            game.karts[0].boost_ticks(),
            0,
            "spinout must cancel any remaining boost"
        );

        let shell = Hazard::fired_red_shell(&game.karts[1]);
        let dx = (crate::math::cos_q10_fine(game.karts[1].angle_q8()) * 20) >> 10;
        let dy = (crate::math::sin_q10_fine(game.karts[1].angle_q8()) * 20) >> 10;
        assert!(shell.is_ahead(shell.x_texel() + dx, shell.y_texel() + dy));
        assert!(!shell.is_ahead(shell.x_texel() - dx, shell.y_texel() - dy));
    }

    #[test]
    fn ghost_steals_rival_item_and_phases_through_hazards() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        game.karts[1].collect_item(ItemKind::SuperStar);
        game.karts[0].collect_item(ItemKind::Ghost);
        game.fire_item(0);

        assert!(game.karts[0].is_ghost());
        assert_eq!(
            game.karts[0].held_item(),
            ItemKind::SuperStar,
            "ghost must steal rival's held item"
        );
        assert_eq!(game.karts[1].held_item(), ItemKind::None);

        let mut banana = Hazard::dropped_banana(&game.karts[2]);
        while !banana.is_active() {
            assert!(banana.advance(&game.track));
        }
        move_kart_to(&mut game.karts[0], banana.x_texel(), banana.y_texel());
        assert!(
            !banana.hits(&game.karts[0]),
            "ghost kart must phase through hazards"
        );
    }

    #[test]
    fn banana_arms_after_drop_arc_uses_tight_hitbox_and_flings_visibly_on_hit() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        let mut banana = Hazard::dropped_banana(&game.karts[1]);
        assert!(!banana.is_active(), "newly dropped banana must arm first");
        assert!(banana.z_lift() > 0, "dropping banana must arc downward");

        // Same-tick protection: kart directly on top during drop-arc is not hit invisibly.
        move_kart_to(&mut game.karts[0], banana.x_texel(), banana.y_texel());
        game.hazards[0] = Some(banana);
        game.step_hazards();
        assert_eq!(
            game.karts[0].spin_ticks(),
            0,
            "same-tick drop must not spin out a trailing kart before the banana renders"
        );

        // Advance until armed and grounded.
        while !banana.is_active() {
            assert!(banana.advance(&game.track));
        }
        assert_eq!(banana.z_lift(), 0);

        // A kart 10 texels away (outside visual contact) must pass safely.
        move_kart_to(&mut game.karts[0], banana.x_texel() + 10, banana.y_texel());
        assert!(
            !banana.hits(&game.karts[0]),
            "banana must not hit karts passing 10 texels away"
        );

        // A kart within visual contact (<= 7 texels) slips and flings the peel visibly.
        move_kart_to(&mut game.karts[0], banana.x_texel() + 6, banana.y_texel());
        game.hazards[0] = Some(banana);
        game.step_hazards();
        assert!(
            game.karts[0].spin_ticks() > 0,
            "contacting an armed banana must spin out the kart"
        );
        let flung = game.hazards[0].expect("struck banana must remain visible while flung");
        assert!(!flung.is_active() && !flung.blocks_road());
        game.step_hazards();
        assert!(
            game.hazards[0].is_some_and(|h| h.z_lift() > 0),
            "flung banana must pop upward so the player sees what caused the spinout"
        );
        for _ in 0..20 {
            game.step_hazards();
        }
        assert!(game.hazards[0].is_none());
    }

    #[test]
    fn rank_item_rolls_cover_all_eight_items() {
        let mut game = BadgerKartSession::new();
        let mut seen = [false; 8];
        for rank in 1..=4u8 {
            for _ in 0..80 {
                let idx = match game.roll_item_for_rank(rank) {
                    ItemKind::TurboBerry => 0,
                    ItemKind::Banana => 1,
                    ItemKind::BadgerShell => 2,
                    ItemKind::RedShell => 3,
                    ItemKind::SuperStar => 4,
                    ItemKind::Lightning => 5,
                    ItemKind::Feather => 6,
                    ItemKind::Ghost => 7,
                    ItemKind::None => panic!("item box must never roll ItemKind::None"),
                };
                seen[idx] = true;
            }
        }
        assert!(
            seen.iter().all(|&s| s),
            "all 8 Super Mario Kart-inspired items must be rollable across ranks: {seen:?}"
        );
    }

    #[test]
    fn best_lap_record_tracks_fastest_lap_per_circuit() {
        let mut game = BadgerKartSession::new();
        game.start_racing_now();
        assert_eq!(game.best_lap_ms(TrackId::BadgerCircuit), None);
        assert!(!game.celebration_active());

        // First lap: 300 ticks (~9.9 s) sets the initial record.
        game.race_ticks = 300;
        game.record_p1_lap_time();
        assert_eq!(
            game.best_lap_ms(TrackId::BadgerCircuit),
            Some(300 * STEP_INTERVAL_MS as u32)
        );
        assert!(game.new_record_ticks > 0);

        // Slower second lap (350 ticks) must NOT overwrite the best lap.
        game.new_record_ticks = 0;
        game.race_ticks = 650;
        game.record_p1_lap_time();
        assert_eq!(
            game.best_lap_ms(TrackId::BadgerCircuit),
            Some(300 * STEP_INTERVAL_MS as u32)
        );
        assert_eq!(game.new_record_ticks, 0);

        // Faster third lap (240 ticks) beats the record and re-triggers the REC! badge.
        game.race_ticks = 890;
        game.record_p1_lap_time();
        assert_eq!(
            game.best_lap_ms(TrackId::BadgerCircuit),
            Some(240 * STEP_INTERVAL_MS as u32)
        );
        assert!(game.new_record_ticks > 0);
        // Other circuits remain untouched.
        assert_eq!(game.best_lap_ms(TrackId::FrostLake), None);
    }

    fn four_human_test_karts() -> [Kart; MAX_RACERS] {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        core::array::from_fn(|i| {
            let ctrl = if i < 4 {
                ControllerKind::Gamepad(i as u8)
            } else {
                ControllerKind::Cpu
            };
            Kart::on_grid(i as u8, ctrl, &track, 0)
        })
    }

    #[test]
    fn finish_gate_concludes_immediately_when_all_four_humans_finish() {
        let mut karts = four_human_test_karts();
        let mut gate = FinishGate::new();
        assert!(!gate.concluded(&karts));
        assert_eq!(gate.countdown_secs(), None);

        for kart in &mut karts[..3] {
            gate.register_finish(kart);
        }
        assert!(!gate.concluded(&karts));
        assert_eq!(gate.countdown_secs(), Some(30));

        gate.register_finish(&mut karts[3]);
        assert!(gate.concluded(&karts));
        assert_eq!(gate.countdown_secs(), None);
    }

    #[test]
    fn finish_gate_concludes_after_countdown_when_fourth_player_stalls() {
        let mut karts = four_human_test_karts();
        let mut gate = FinishGate::new();
        gate.register_finish(&mut karts[0]);
        assert!(!gate.concluded(&karts));
        assert_eq!(gate.countdown_secs(), Some(30));

        for _ in 0..(FinishGate::COUNTDOWN_TICKS - 1) {
            assert!(!gate.concluded(&karts));
        }
        assert!(gate.concluded(&karts));
    }

    #[test]
    fn four_player_race_concludes_after_countdown_and_autopilot_drives_finished_humans() {
        use crate::entity::LapStatus;

        let mut game = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        assert_eq!(game.human_player_count(), 4);
        game.start_racing_now();

        // Advance slots 0..3 around all 3 laps via their checkpoints while P4 (slot 3) stays parked.
        let wps = *game.track.waypoints();
        for slot in 0..3usize {
            for _lap in 0..crate::entity::TOTAL_LAPS {
                for wp in &wps {
                    move_kart_to(&mut game.karts[slot], wp.x, wp.y);
                    let ev = game.karts[slot].step(
                        KartInput::default(),
                        &game.track,
                        game.race_class,
                        RacePace::STANDARD,
                    );
                    if ev.lap_event == LapEvent::CrossedFinish {
                        game.finish_gate.register_finish(&mut game.karts[slot]);
                    }
                }
            }
            move_kart_to(&mut game.karts[slot], wps[0].x, wps[0].y);
            let ev = game.karts[slot].step(
                KartInput::default(),
                &game.track,
                game.race_class,
                RacePace::STANDARD,
            );
            if ev.lap_event == LapEvent::CrossedFinish {
                game.finish_gate.register_finish(&mut game.karts[slot]);
            }
            assert!(
                matches!(game.karts[slot].lap_status(), LapStatus::Finished { .. }),
                "human slot {slot} must be marked finished after 3 laps"
            );
        }
        assert!(!game.karts[3].finished(), "parked P4 must not be finished");

        // Stepping simulation with zero gamepad input must keep finished P1 rolling via autopilot
        // and activate the finish countdown.
        let p1_start = (game.karts[0].x_q8(), game.karts[0].y_q8());
        for _ in 0..15 {
            game.step_simulation();
        }
        let p1_after = (game.karts[0].x_q8(), game.karts[0].y_q8());
        assert_ne!(
            p1_start, p1_after,
            "finished human kart must be steered by autopilot instead of stopping or taking manual laps"
        );
        assert!(game.finish_gate.countdown_secs().is_some());
        assert_eq!(game.phase(), GamePhase::Racing);

        // Run through the rest of the 30-second finish countdown; the race must conclude cleanly.
        for _ in 0..FinishGate::COUNTDOWN_TICKS {
            if matches!(game.phase(), GamePhase::RaceOver { .. }) {
                break;
            }
            game.step_simulation();
        }
        assert!(
            matches!(game.phase(), GamePhase::RaceOver { .. }),
            "4P race must conclude cleanly after finish countdown even if P4 never finishes, got {:?}",
            game.phase()
        );
    }
}
