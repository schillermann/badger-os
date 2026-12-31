//! Core light-cycles simulation state machine (`BadgerCyclesSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{AppInput, ArcadeGame, GamepadState, TickEffect};

use crate::ai;
use crate::arena::{Arena, CellState, Cycle, Direction, MAX_PLAYERS};
use crate::sound::{BadgerCyclesSynth, SoundEffect, SoundToggle};

/// Fixed simulation step interval in milliseconds (`45 ms` ≈ 22.2 steps/sec).
pub const STEP_INTERVAL_MS: u16 = 45;
/// Number of round wins required to become Match Champion.
pub const TARGET_WINS: u8 = 3;

const ROUND_OVER_DURATION_MS: u16 = 1_800;
const MAX_TICK_DT_MS: u16 = 150;
const KEYBOARD_TURBO_HOLD_TICKS: u8 = 3;

/// High-level lifecycle phase of [`BadgerCyclesSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active light-cycle arena combat.
    Playing,
    /// Brief intermission after a round ends (`winner = None` on simultaneous draw).
    RoundOver {
        /// Winning player index (`0..4`), or `None` for a simultaneous crash draw.
        winner: Option<u8>,
        /// Remaining intermission time in milliseconds before the next round starts.
        remaining_ms: u16,
    },
    /// Gameplay paused by a player (`Start` / `P`).
    Paused,
    /// First player reached [`TARGET_WINS`] round victories; awaiting restart.
    MatchOver {
        /// Champion player index (`0..4`).
        champion: u8,
    },
}

/// Hardware-blind, zero-heap 1–4 player neon Light Cycles session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerCyclesSession {
    language: LanguageTag,
    phase: GamePhase,
    arena: Arena,
    cycles: [Cycle; MAX_PLAYERS],
    wins: [u8; MAX_PLAYERS],
    round: u8,
    connected_gamepads: u8,
    prev_pads: [GamepadState; MAX_PLAYERS],
    keyboard_turbo_ticks: u8,
    tick_count: u32,
    round_ticks: u16,
    step_accum_ms: u16,
    last_now_ms: Option<u64>,
    synth: BadgerCyclesSynth,
}

impl BadgerCyclesSession {
    /// Creates a fresh English session with 0 connected gamepads (P1 keyboard + 3 AI bots).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Creates a fresh session in `language` with 0 connected gamepads (P1 keyboard + 3 AI bots).
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_language_and_gamepads(language, 0)
    }

    /// Creates a fresh session in `language` with connected gamepad bitmask `connected_gamepads`
    /// (`bits 0..4` for pads `0..4`; when `0`, P1 is human keyboard and P2..P4 are AI bots).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        let mut session = Self {
            language,
            phase: GamePhase::Playing,
            arena: Arena::empty(),
            cycles: spawn_all_cycles(),
            wins: [0; MAX_PLAYERS],
            round: 1,
            connected_gamepads: connected_gamepads & 0x0F,
            prev_pads: [GamepadState::new(0, 0, 0); MAX_PLAYERS],
            keyboard_turbo_ticks: 0,
            tick_count: 0,
            round_ticks: 0,
            step_accum_ms: 0,
            last_now_ms: None,
            synth: BadgerCyclesSynth::new(),
        };
        session.stamp_cycle_spawns();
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

    /// Current round number (`1`-based).
    #[must_use]
    pub const fn round(&self) -> u8 {
        self.round
    }

    /// Cumulative round wins for players `P1..P4`.
    #[must_use]
    pub const fn wins(&self) -> [u8; MAX_PLAYERS] {
        self.wins
    }

    /// Number of light cycles currently alive in the active round.
    #[must_use]
    pub fn alive_count(&self) -> usize {
        self.cycles.iter().filter(|c| c.is_alive()).count()
    }

    /// Read-only access to the nibble-packed `64×48` arena grid.
    #[must_use]
    pub const fn arena(&self) -> &Arena {
        &self.arena
    }

    /// Read-only access to all 4 light cycles.
    #[must_use]
    pub const fn cycles(&self) -> &[Cycle; MAX_PLAYERS] {
        &self.cycles
    }

    /// Connected USB gamepad bitmask (`bits 0..4`).
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.connected_gamepads
    }

    /// Local audio mute toggle state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Number of simulation ticks elapsed in the current round.
    #[must_use]
    pub const fn round_ticks(&self) -> u16 {
        self.round_ticks
    }

    /// Number of human-controlled player slots (`1..=MAX_PLAYERS`).
    #[must_use]
    pub const fn human_count(&self) -> usize {
        if self.connected_gamepads == 0 {
            1
        } else {
            self.connected_gamepads.count_ones() as usize
        }
    }

    /// Returns `true` when player `slot` (`0..4`) is human-controlled rather than AI-driven.
    #[must_use]
    pub const fn is_human(&self, slot: usize) -> bool {
        if slot >= MAX_PLAYERS {
            return false;
        }
        if self.connected_gamepads == 0 {
            slot == 0
        } else {
            (self.connected_gamepads & (1u8 << slot)) != 0
        }
    }

    /// Resets the entire match back to Round 1 with zero wins while preserving language,
    /// connected gamepads, and audio mute preference.
    pub fn restart(&mut self) {
        let muted = self.synth.toggle().is_muted();
        let lang = self.language;
        let pads = self.connected_gamepads;
        *self = Self::with_language_and_gamepads(lang, pads);
        if muted {
            self.synth.toggle_mute();
        }
    }

    /// Advances the simulation deterministically by one [`STEP_INTERVAL_MS`] (`45 ms`) tick.
    pub fn step_tick(&mut self) {
        let _ = self.step_ms(STEP_INTERVAL_MS);
    }

    /// Advances the simulation by `dt_ms` milliseconds; returns `true` when visible state changed.
    pub fn step_ms(&mut self, dt_ms: u16) -> bool {
        if dt_ms == 0 {
            return false;
        }
        match self.phase {
            GamePhase::Paused | GamePhase::MatchOver { .. } => false,
            GamePhase::RoundOver {
                winner,
                remaining_ms,
            } => {
                for cycle in &mut self.cycles {
                    cycle.tick_crash_anim();
                }
                if dt_ms >= remaining_ms {
                    self.advance_to_next_round();
                } else {
                    self.phase = GamePhase::RoundOver {
                        winner,
                        remaining_ms: remaining_ms - dt_ms,
                    };
                }
                true
            }
            GamePhase::Playing => {
                self.step_accum_ms = self.step_accum_ms.saturating_add(dt_ms);
                let mut changed = false;
                while self.step_accum_ms >= STEP_INTERVAL_MS && self.phase == GamePhase::Playing {
                    self.step_accum_ms -= STEP_INTERVAL_MS;
                    self.step_playing_tick();
                    changed = true;
                }
                changed
            }
        }
    }

    fn stamp_cycle_spawns(&mut self) {
        for cycle in &self.cycles {
            self.arena.set_cell(
                usize::from(cycle.col()),
                usize::from(cycle.row()),
                CellState::Trail(cycle.id()),
            );
        }
    }

    fn advance_to_next_round(&mut self) {
        self.round = self.round.saturating_add(1);
        self.arena.clear();
        self.cycles = spawn_all_cycles();
        self.stamp_cycle_spawns();
        self.keyboard_turbo_ticks = 0;
        self.round_ticks = 0;
        self.step_accum_ms = 0;
        self.phase = GamePhase::Playing;
        self.synth.resume_bgm();
    }

    fn step_playing_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        self.round_ticks = self.round_ticks.saturating_add(1);

        // Advance crash spark timers for already-crashed cycles.
        for cycle in &mut self.cycles {
            cycle.tick_crash_anim();
        }

        // Compute AI steering for non-human slots.
        for i in 0..MAX_PLAYERS {
            if !self.is_human(i) && self.cycles[i].is_alive() {
                let decision = ai::choose_action(&self.arena, &self.cycles[i], self.tick_count);
                let _ = self.cycles[i].steer(decision.dir);
                self.cycles[i].set_turbo_held(decision.turbo);
            }
        }

        // Apply temporary keyboard turbo hold for P1.
        let mut turbo_active = [false; MAX_PLAYERS];
        for (i, slot_turbo) in turbo_active.iter_mut().enumerate() {
            let kb_turbo = i == 0 && self.keyboard_turbo_ticks > 0;
            if self.cycles[i].is_alive() {
                *slot_turbo =
                    self.cycles[i].is_turbo_active() || (kb_turbo && self.cycles[i].boost() > 0);
            }
        }
        self.keyboard_turbo_ticks = self.keyboard_turbo_ticks.saturating_sub(1);

        // Pass 0: all alive cycles advance 1 cell along their queued direction.
        self.run_movement_pass([true; MAX_PLAYERS], true);

        // Pass 1: surviving turbo-boosting cycles advance a 2nd cell in the same direction.
        if turbo_active.iter().any(|&t| t) {
            self.run_movement_pass(turbo_active, false);
        }

        // Update boost gauges (drain on turbo ticks, recharge every 2nd tick when released).
        let recharge = (self.tick_count & 1) == 0;
        for (i, &used) in turbo_active.iter().enumerate() {
            if self.cycles[i].is_alive() {
                self.cycles[i].update_boost(used, recharge);
            }
        }

        self.evaluate_round_end();
    }

    fn run_movement_pass(&mut self, movers: [bool; MAX_PLAYERS], commit_queued: bool) {
        let mut targets: [Option<(i16, i16)>; MAX_PLAYERS] = [None; MAX_PLAYERS];
        for (i, &should_move) in movers.iter().enumerate() {
            if should_move && self.cycles[i].is_alive() {
                let pos = if commit_queued {
                    self.cycles[i].next_step_pos()
                } else {
                    self.cycles[i].continued_step_pos()
                };
                targets[i] = Some(pos);
            }
        }

        let mut crashed = [false; MAX_PLAYERS];
        for i in 0..MAX_PLAYERS {
            let Some((nx, ny)) = targets[i] else {
                continue;
            };
            if !self.arena.is_free(nx, ny) {
                crashed[i] = true;
                continue;
            }
            // Check simultaneous head-on collision with any other cycle targeting the same cell.
            for (j, other) in targets.iter().enumerate() {
                if i != j && *other == Some((nx, ny)) {
                    crashed[i] = true;
                    break;
                }
            }
        }

        let mut any_crash = false;
        for i in 0..MAX_PLAYERS {
            let Some((nx, ny)) = targets[i] else {
                continue;
            };
            if crashed[i] {
                self.cycles[i].crash();
                any_crash = true;
            } else {
                let col = nx as u8;
                let row = ny as u8;
                self.cycles[i].advance_to(col, row);
                self.arena.set_cell(
                    usize::from(col),
                    usize::from(row),
                    CellState::Trail(i as u8),
                );
            }
        }

        if any_crash {
            self.synth.play(SoundEffect::Crash);
        }
    }

    fn evaluate_round_end(&mut self) {
        let mut alive = 0usize;
        let mut last_alive = 0u8;
        for cycle in &self.cycles {
            if cycle.is_alive() {
                alive += 1;
                last_alive = cycle.id();
            }
        }

        if alive > 1 {
            return;
        }

        self.keyboard_turbo_ticks = 0;
        for cycle in &mut self.cycles {
            cycle.set_turbo_held(false);
        }

        if alive == 1 {
            let w = last_alive as usize;
            self.wins[w] = self.wins[w].saturating_add(1);
            if self.wins[w] >= TARGET_WINS {
                self.phase = GamePhase::MatchOver {
                    champion: last_alive,
                };
                self.synth.pause_bgm();
                self.synth.play(SoundEffect::Champion);
            } else {
                self.phase = GamePhase::RoundOver {
                    winner: Some(last_alive),
                    remaining_ms: ROUND_OVER_DURATION_MS,
                };
                self.synth.play(SoundEffect::RoundWin);
            }
        } else {
            self.phase = GamePhase::RoundOver {
                winner: None,
                remaining_ms: ROUND_OVER_DURATION_MS,
            };
        }
    }

    fn steer_player(&mut self, slot: usize, dir: Direction) -> bool {
        if self.phase != GamePhase::Playing || slot >= MAX_PLAYERS {
            return false;
        }
        if self.cycles[slot].steer(dir) {
            self.synth.play(SoundEffect::Turn);
            true
        } else {
            false
        }
    }

    fn trigger_keyboard_turbo(&mut self) -> bool {
        if self.phase != GamePhase::Playing || !self.cycles[0].is_alive() {
            return false;
        }
        if self.cycles[0].boost() == 0 {
            return false;
        }
        self.keyboard_turbo_ticks = KEYBOARD_TURBO_HOLD_TICKS;
        self.synth.play(SoundEffect::Turbo);
        true
    }

    fn toggle_pause(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                self.synth.pause_bgm();
                true
            }
            GamePhase::Paused => {
                self.phase = GamePhase::Playing;
                self.synth.resume_bgm();
                true
            }
            GamePhase::RoundOver { .. } | GamePhase::MatchOver { .. } => false,
        }
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        let idx = usize::from(pad.pad_id());
        if idx >= MAX_PLAYERS {
            return false;
        }
        let prev = self.prev_pads[idx];
        self.prev_pads[idx] = pad;

        let start_edge = pad.button(10) && !prev.button(10);
        let r1_edge = pad.button(6) && !prev.button(6);
        let b1_edge = pad.button(1) && !prev.button(1);
        let b3_edge = pad.button(3) && !prev.button(3);

        if r1_edge {
            self.synth.toggle_mute();
            return true;
        }

        if matches!(self.phase, GamePhase::MatchOver { .. }) {
            if start_edge || b1_edge || b3_edge {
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

        if pad.up() && !prev.up() {
            changed |= self.steer_player(idx, Direction::Up);
        } else if pad.down() && !prev.down() {
            changed |= self.steer_player(idx, Direction::Down);
        } else if pad.left() && !prev.left() {
            changed |= self.steer_player(idx, Direction::Left);
        } else if pad.right() && !prev.right() {
            changed |= self.steer_player(idx, Direction::Right);
        }

        let turbo_now = pad.button(1) || pad.button(3);
        let turbo_prev = prev.button(1) || prev.button(3);
        self.cycles[idx].set_turbo_held(turbo_now);
        if turbo_now && !turbo_prev && self.cycles[idx].is_alive() && self.cycles[idx].boost() > 0 {
            self.synth.play(SoundEffect::Turbo);
            changed = true;
        }

        changed
    }

    #[cfg(test)]
    pub(crate) fn set_test_wins(&mut self, wins: [u8; MAX_PLAYERS]) {
        self.wins = wins;
    }

    #[cfg(test)]
    pub(crate) fn set_test_cell(&mut self, col: usize, row: usize, state: CellState) {
        self.arena.set_cell(col, row, state);
    }

    #[cfg(test)]
    pub(crate) fn kill_test_cycle(&mut self, idx: usize) {
        if idx < MAX_PLAYERS {
            self.cycles[idx].crash();
        }
    }
}

impl Default for BadgerCyclesSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerCyclesSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerCyclesSession {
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
        if self.step_ms(dt) {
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
            AppInput::Char('p' | 'P') => self.toggle_pause(),
            AppInput::Enter => match self.phase {
                GamePhase::MatchOver { .. } => {
                    self.restart();
                    true
                }
                GamePhase::RoundOver { .. } => {
                    self.advance_to_next_round();
                    true
                }
                GamePhase::Playing | GamePhase::Paused => self.toggle_pause(),
            },
            AppInput::Char(' ') => {
                if matches!(self.phase, GamePhase::MatchOver { .. }) {
                    self.restart();
                    true
                } else {
                    self.trigger_keyboard_turbo()
                }
            }
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.steer_player(0, Direction::Up),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                self.steer_player(0, Direction::Down)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                self.steer_player(0, Direction::Left)
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                self.steer_player(0, Direction::Right)
            }
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.keyboard_turbo_ticks = 0;
        for cycle in &mut self.cycles {
            cycle.set_turbo_held(false);
        }
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.connected_gamepads = mask & 0x0F;
    }

    fn handle_confirm(&mut self) -> bool {
        match self.phase {
            GamePhase::MatchOver { .. } => {
                self.restart();
                true
            }
            GamePhase::Paused => self.toggle_pause(),
            GamePhase::RoundOver { .. } => {
                self.advance_to_next_round();
                true
            }
            GamePhase::Playing => self.trigger_keyboard_turbo(),
        }
    }
}

const fn spawn_all_cycles() -> [Cycle; MAX_PLAYERS] {
    [
        Cycle::spawn(0),
        Cycle::spawn(1),
        Cycle::spawn(2),
        Cycle::spawn(3),
    ]
}
