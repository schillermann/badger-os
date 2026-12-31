//! Game session state machine, 4-player USB gamepad + keyboard input handling, item/hazard
//! simulation, Grand Prix cup progression, and [`ArcadeGame`] implementation for Badger Kart.

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GameHud, GamepadState, MediaSurfaceSource, TickEffect, UiFault,
    UiTree, UiTreeSource,
};

use crate::ai::WaypointDriver;
use crate::entity::{
    ControllerKind, Hazard, ItemKind, Kart, KartInput, RaceClass, CUP_POINTS, MAX_HAZARDS,
    MAX_PLAYERS,
};
use crate::math::{isqrt_u32, LcgRng, POS_SHIFT};
use crate::mode7::{RaceScene, BADGER_KART_SURFACE_ID};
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

const SETUP_ROW_COUNT: u8 = 3;
const SETUP_ROW_ITEMS: u8 = 2;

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
    Items,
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

    fn assignments(&self) -> [ControllerKind; MAX_PLAYERS] {
        let mut out = [ControllerKind::Cpu; MAX_PLAYERS];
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
            state.button(BTN_B4) || state.button(BTN_L2) || state.down(),
            state.button(BTN_B2) || state.button(BTN_R1),
            rising.button(BTN_B3) || rising.button(BTN_L1),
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

/// Complete zero-heap, `#![no_std]` Badger Kart game session.
#[derive(Clone, Copy)]
pub struct BadgerKartSession {
    language: LanguageTag,
    phase: GamePhase,
    setup_focus: u8,
    race_class: RaceClass,
    races_completed: u8,
    track: TrackMap,
    karts: [Kart; MAX_PLAYERS],
    hazards: [Option<Hazard>; MAX_HAZARDS],
    item_box_cooldowns: [u16; MAX_ITEM_BOXES],
    next_finish_order: u8,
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
    /// Creates a new English session with 0 connected gamepads (P1 Keyboard + 3 CPU).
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
        let karts = [
            Kart::on_grid(0, controllers[0], &track, 0),
            Kart::on_grid(1, controllers[1], &track, 0),
            Kart::on_grid(2, controllers[2], &track, 0),
            Kart::on_grid(3, controllers[3], &track, 0),
        ];
        Self {
            language,
            phase: GamePhase::Setup,
            setup_focus: 0,
            race_class: RaceClass::Cc100,
            races_completed: 0,
            track,
            karts,
            hazards: [None; MAX_HAZARDS],
            item_box_cooldowns: [0; MAX_ITEM_BOXES],
            next_finish_order: 1,
            pads,
            keys: KeyboardDriver::default(),
            clock: RaceClock::default(),
            rng: LcgRng::new(0xBAD6_E747),
            synth: BadgerKartSynth::new(),
        }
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
        self.setup_focus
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
    pub const fn karts(&self) -> &[Kart; MAX_PLAYERS] {
        &self.karts
    }

    #[must_use]
    pub const fn sound_on(&self) -> bool {
        self.synth.toggle_state().is_on()
    }

    /// Number of human players currently assigned (`1..=4`).
    #[must_use]
    pub fn human_player_count(&self) -> u8 {
        self.karts
            .iter()
            .filter(|k| k.controller().is_human())
            .count() as u8
    }

    /// Returns 1-based live race placement (`1..=4`) for each kart slot `0..4`.
    #[must_use]
    pub fn live_ranks(&self) -> [u8; MAX_PLAYERS] {
        let mut progress = [0i32; MAX_PLAYERS];
        for (i, k) in self.karts.iter().enumerate() {
            progress[i] = k.race_progress(&self.track);
        }
        let mut ranks = [1u8; MAX_PLAYERS];
        for i in 0..MAX_PLAYERS {
            let mut rank = 1u8;
            for j in 0..MAX_PLAYERS {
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
                GamePhase::Setup | GamePhase::Items => {
                    self.start_race();
                    true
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
            ACTION_SHOW_ITEMS => {
                self.phase = if self.phase == GamePhase::Items {
                    GamePhase::Setup
                } else {
                    self.synth.update_engine(0, false, false);
                    GamePhase::Items
                };
                true
            }
            _ => false,
        }
    }

    fn scene(&self) -> RaceScene<'_> {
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
    }

    fn reset_grid(&mut self, keep_cup_points: bool) {
        let controllers = self.pads.assignments();
        for (idx, kart) in self.karts.iter_mut().enumerate() {
            let pts = if keep_cup_points {
                kart.cup_points()
            } else {
                0
            };
            *kart = Kart::on_grid(idx as u8, controllers[idx], &self.track, pts);
        }
        self.hazards = [None; MAX_HAZARDS];
        self.item_box_cooldowns = [0; MAX_ITEM_BOXES];
        self.next_finish_order = 1;
        self.keys.reset();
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
        for cd in &mut self.item_box_cooldowns {
            *cd = cd.saturating_sub(1);
        }

        let cpu = WaypointDriver::new(&self.karts, &self.track, self.clock.tick);
        let mut inputs = [KartInput::default(); MAX_PLAYERS];
        for (slot, inp) in inputs.iter_mut().enumerate() {
            *inp = match self.karts[slot].controller() {
                ControllerKind::Gamepad(pad) => self.pads.kart_input(usize::from(pad)),
                ControllerKind::Keyboard => self.keys.sample_and_clear_item(),
                ControllerKind::Cpu => cpu.drive(slot),
            };
        }

        for (slot, &inp) in inputs.iter().enumerate() {
            if inp.use_item() && self.karts[slot].held_item() != ItemKind::None {
                self.fire_item(slot);
            }
            let ev = self.karts[slot].step(
                inp,
                &self.track,
                self.race_class,
                &mut self.next_finish_order,
            );
            if slot == 0 {
                if ev.hopped {
                    self.synth.play(KartSfx::Hop);
                }
                if ev.mini_turbo || ev.boost_pad {
                    self.synth.play(KartSfx::Boost);
                }
                if ev.lap_completed {
                    self.synth.play(KartSfx::LapFanfare);
                }
                if ev.finished {
                    self.synth.play(KartSfx::FinishFanfare);
                }
            }
        }

        self.resolve_kart_bumps();
        self.collect_item_boxes();
        self.step_hazards();

        self.synth.update_engine(
            self.karts[0].speed_q8(),
            self.karts[0].drifting() != 0,
            true,
        );

        if self
            .karts
            .iter()
            .filter(|k| k.controller().is_human())
            .all(Kart::finished)
        {
            self.conclude_race();
        }
    }

    fn resolve_kart_bumps(&mut self) {
        const MIN_SEP_TEXELS: i32 = 14;
        const MIN_SEP_Q8: i32 = MIN_SEP_TEXELS << POS_SHIFT;

        for i in 0..MAX_PLAYERS {
            for j in (i + 1)..MAX_PLAYERS {
                let dx = self.karts[j].x_q8() - self.karts[i].x_q8();
                let dy = self.karts[j].y_q8() - self.karts[i].y_q8();
                let dx_tex = dx >> POS_SHIFT;
                let dy_tex = dy >> POS_SHIFT;
                let d_sq = dx_tex * dx_tex + dy_tex * dy_tex;
                if d_sq < MIN_SEP_TEXELS * MIN_SEP_TEXELS {
                    let (push_x, push_y) = if dx == 0 && dy == 0 {
                        (MIN_SEP_Q8 / 2, 0)
                    } else {
                        let dist_q8 = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
                        let half_overlap = ((MIN_SEP_Q8 - dist_q8) / 2).clamp(64, 1024);
                        ((dx * half_overlap) / dist_q8, (dy * half_overlap) / dist_q8)
                    };
                    self.karts[i].apply_bump(-push_x, -push_y);
                    self.karts[j].apply_bump(push_x, push_y);
                }
            }
        }
    }

    fn collect_item_boxes(&mut self) {
        let ranks = self.live_ranks();
        for slot in 0..MAX_PLAYERS {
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
        match self.karts[slot].consume_item() {
            ItemKind::None => {}
            ItemKind::TurboBerry => {
                self.karts[slot].trigger_boost(36);
                if slot == 0 {
                    self.synth.play(KartSfx::Boost);
                }
            }
            ItemKind::Banana => {
                self.spawn_hazard(Hazard::dropped_banana(&self.karts[slot]));
                if slot == 0 {
                    self.synth.play(KartSfx::ItemFire);
                }
            }
            ItemKind::BadgerShell => {
                self.spawn_hazard(Hazard::fired_shell(&self.karts[slot]));
                if slot == 0 {
                    self.synth.play(KartSfx::ItemFire);
                }
            }
        }
    }

    fn spawn_hazard(&mut self, hazard: Hazard) {
        if let Some(slot) = self.hazards.iter_mut().find(|h| h.is_none()) {
            *slot = Some(hazard);
        } else {
            self.hazards[0] = Some(hazard);
        }
    }

    fn step_hazards(&mut self) {
        for slot in &mut self.hazards {
            let Some(mut h) = *slot else {
                continue;
            };
            if !h.advance(&self.track) {
                *slot = None;
                continue;
            }
            let mut hit = false;
            for (k_idx, kart) in self.karts.iter_mut().enumerate() {
                if h.hits(kart) {
                    kart.trigger_spinout();
                    if k_idx == 0 {
                        self.synth.play(KartSfx::Spinout);
                    }
                    hit = true;
                    break;
                }
            }
            *slot = if hit { None } else { Some(h) };
        }
    }

    fn roll_item_for_rank(&mut self, rank: u8) -> ItemKind {
        let r = self.rng.next_bounded(100);
        match rank {
            1 => {
                if r < 60 {
                    ItemKind::Banana
                } else if r < 88 {
                    ItemKind::BadgerShell
                } else {
                    ItemKind::TurboBerry
                }
            }
            2 | 3 => {
                if r < 40 {
                    ItemKind::TurboBerry
                } else if r < 75 {
                    ItemKind::BadgerShell
                } else {
                    ItemKind::Banana
                }
            }
            _ => {
                if r < 65 {
                    ItemKind::TurboBerry
                } else {
                    ItemKind::BadgerShell
                }
            }
        }
    }

    fn conclude_race(&mut self) {
        let ranks = self.live_ranks();
        let mut winner = 0u8;
        for (slot, &rank) in ranks.iter().enumerate() {
            let pts = CUP_POINTS[usize::from(rank.saturating_sub(1)).min(MAX_PLAYERS - 1)];
            self.karts[slot].award_cup_points(pts);
            if rank == 1 {
                winner = slot as u8;
            }
        }
        self.races_completed = self.races_completed.saturating_add(1);
        self.synth.play(KartSfx::FinishFanfare);

        if self.races_completed >= 4 {
            let mut champ = 0usize;
            for i in 1..MAX_PLAYERS {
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

    fn handle_setup_nav(
        &mut self,
        up: bool,
        down: bool,
        left: bool,
        right: bool,
        confirm: bool,
    ) -> bool {
        if up {
            self.setup_focus = (self.setup_focus + SETUP_ROW_COUNT - 1) % SETUP_ROW_COUNT;
            return true;
        }
        if down {
            self.setup_focus = (self.setup_focus + 1) % SETUP_ROW_COUNT;
            return true;
        }
        if left || right {
            if self.setup_focus == 0 {
                let next = if right {
                    self.track.id().next()
                } else {
                    self.track.id().prev()
                };
                self.select_track(next);
                return true;
            }
            if self.setup_focus == 1 {
                self.race_class = if right {
                    self.race_class.next()
                } else {
                    self.race_class.prev()
                };
                return true;
            }
            return false;
        }
        if confirm {
            if self.setup_focus == SETUP_ROW_ITEMS {
                self.phase = GamePhase::Items;
            } else {
                self.start_race();
            }
            return true;
        }
        false
    }
}

impl MediaSurfaceSource for BadgerKartSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_KART_SURFACE_ID {
            return Color::rgb(12, 16, 28);
        }
        self.scene().sample_pixel(x, y)
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != BADGER_KART_SURFACE_ID {
            out.fill(Color::rgb(12, 16, 28));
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
                    self.phase = GamePhase::Setup;
                    self.synth.update_engine(0, false, false);
                    return true;
                }
                if (rising_btns & BTN_B10_MASK) != 0 {
                    return match self.phase {
                        GamePhase::Setup => self.handle_setup_nav(false, false, false, false, true),
                        GamePhase::Items => {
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
                    GamePhase::Setup => self.handle_setup_nav(
                        (rising_dirs & GamepadState::DIR_UP) != 0,
                        (rising_dirs & GamepadState::DIR_DOWN) != 0,
                        (rising_dirs & GamepadState::DIR_LEFT) != 0,
                        (rising_dirs & GamepadState::DIR_RIGHT) != 0,
                        (rising_btns & BTN_B3_MASK) != 0,
                    ),
                    GamePhase::Items
                        if (rising_btns & (BTN_B2_MASK | BTN_B3_MASK | BTN_B4_MASK)) != 0 =>
                    {
                        self.phase = GamePhase::Setup;
                        true
                    }
                    GamePhase::Items => false,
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
                GamePhase::Setup => self.handle_setup_nav(true, false, false, false, false),
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.cruise = true;
                    self.keys.brake_ticks = 0;
                    true
                }
                _ => false,
            },
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(false, true, false, false, false),
                GamePhase::Racing => {
                    self.keys.cruise = false;
                    self.keys.brake_ticks = 8;
                    true
                }
                _ => false,
            },
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(false, false, true, false, false),
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.steer = -1;
                    self.keys.steer_ticks = 6;
                    true
                }
                _ => false,
            },
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(false, false, false, true, false),
                GamePhase::Racing | GamePhase::Countdown { .. } => {
                    self.keys.steer = 1;
                    self.keys.steer_ticks = 6;
                    true
                }
                _ => false,
            },
            AppInput::Char(' ') => match self.phase {
                GamePhase::Setup => self.handle_setup_nav(false, false, false, false, true),
                GamePhase::Items => {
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
                GamePhase::Setup => self.handle_setup_nav(false, false, false, false, true),
                GamePhase::Items => {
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
            AppInput::Escape | AppInput::Backspace => {
                if self.phase == GamePhase::Items {
                    self.phase = GamePhase::Setup;
                    true
                } else {
                    false
                }
            }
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
                self.phase = GamePhase::Setup;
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
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
