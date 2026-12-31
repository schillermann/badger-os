//! Core falling-block simulation state machine (`BadgerFallSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::board::Playfield;
use crate::piece::{ActivePiece, BagRandomizer, PieceKind, Rotation};
use crate::sound::{BadgerFallSynth, SoundEffect, SoundToggle};

/// Default deterministic PRNG seed for a fresh Badger Fall session.
pub const DEFAULT_SEED: u32 = 0xBAD6_FA11;
/// Fixed step size (ms) used by [`BadgerFallSession::step_tick`].
pub const STEP_INTERVAL_MS: u16 = 30;
/// Number of upcoming pieces visible in the preview queue.
pub const PREVIEW_QUEUE_LEN: usize = 2;

const MAX_TICK_DT_MS: u16 = 120;
const LOCK_DELAY_MS: u16 = 450;
const MAX_LOCK_RESETS: u8 = 8;
const LINE_CLEAR_FLASH_MS: u16 = 180;
const DAS_DELAY_MS: u16 = 150;
const ARR_INTERVAL_MS: u16 = 55;
const SOFT_DROP_INTERVAL_MS: u16 = 50;

const ACCENT_CYAN: Color = Color::rgb(0x28, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x1E);

/// High-level lifecycle phase of [`BadgerFallSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active falling-block gameplay.
    Playing,
    /// Brief celebration flash highlighting completed rows before collapsing them.
    Clearing { mask: u32, remaining_ms: u16 },
    /// Gameplay paused by player (`Start` / `P`).
    Paused,
    /// Well topped out; awaiting restart (`Confirm` / `Start` / `Enter`).
    GameOver,
}

/// Gravity drop interval (ms per row) for `level` (`1..=20`).
#[must_use]
pub const fn gravity_interval_ms(level: u16) -> u16 {
    match level {
        0 | 1 => 760,
        2 => 660,
        3 => 570,
        4 => 490,
        5 => 420,
        6 => 360,
        7 => 300,
        8 => 250,
        9 => 210,
        10 => 175,
        11 => 145,
        12 => 120,
        13 => 100,
        14 => 88,
        15 => 78,
        _ => 65,
    }
}

/// Cohesive scoring, level, and combo tracker that renders its own HUD sidebar (Tell, Don't Ask).
#[derive(Clone, Copy, Debug)]
struct Scoreboard {
    score: u32,
    high_score: u32,
    lines: u32,
    level: u16,
    combo: u16,
}

impl Scoreboard {
    const fn new(high_score: u32) -> Self {
        Self {
            score: 0,
            high_score,
            lines: 0,
            level: 1,
            combo: 0,
        }
    }

    fn add_points(&mut self, pts: u32) {
        self.score = self.score.saturating_add(pts);
        if self.score > self.high_score {
            self.high_score = self.score;
        }
    }

    fn reset_combo(&mut self) {
        self.combo = 0;
    }

    /// Records `cleared` rows (`1..=4`) and returns `Some(new_level)` when level increased.
    fn record_clear(&mut self, cleared: u8) -> Option<u16> {
        if cleared == 0 {
            return None;
        }
        let base: u32 = match cleared {
            1 => 100,
            2 => 300,
            3 => 500,
            _ => 800,
        };
        let lvl = u32::from(self.level);
        let combo_bonus = u32::from(self.combo).saturating_mul(50).saturating_mul(lvl);
        self.add_points(base.saturating_mul(lvl).saturating_add(combo_bonus));
        self.combo = self.combo.saturating_add(1);
        self.lines = self.lines.saturating_add(u32::from(cleared));

        let next_level = ((self.lines / 10) + 1).min(20) as u16;
        if next_level > self.level {
            self.level = next_level;
            Some(next_level)
        } else {
            None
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

        let high_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "REKORD" } else { "HIGH" }),
            HudText::from_u32_6(self.high_score),
            ACCENT_GOLD,
            ACCENT_GOLD,
        )
        .with_dim_leading_zeros();

        let level_metric = HudMetric::new(
            HudText::from_str_lossy("LEVEL"),
            HudText::from_u16_2(self.level),
            HUD_LABEL,
            ACCENT_CYAN,
        )
        .with_dim_leading_zeros();

        let lines_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "REIHEN" } else { "LINES" }),
            HudText::from_u32_6(self.lines),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy("BADGER FALL"),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_CYAN,
        )
        .with_metric(score_metric)
        .with_metric(high_metric)
        .with_metric(level_metric)
        .with_metric(lines_metric)
    }
}

/// Gravity and floor lock-delay accumulator for the active falling piece.
#[derive(Clone, Copy, Debug)]
struct DropTimers {
    gravity_accum_ms: u16,
    lock_accum_ms: u16,
    lock_resets: u8,
}

impl DropTimers {
    const fn new() -> Self {
        Self {
            gravity_accum_ms: 0,
            lock_accum_ms: 0,
            lock_resets: 0,
        }
    }

    fn reset(&mut self) {
        *self = Self::new();
    }

    fn reset_lock_if_grounded(&mut self, grounded: bool) {
        if grounded && self.lock_resets < MAX_LOCK_RESETS {
            self.lock_accum_ms = 0;
            self.lock_resets += 1;
        }
    }
}

/// Gamepad edge-detector and DAS/ARR auto-repeat controller.
#[derive(Clone, Copy, Debug)]
struct DasRepeater {
    prev_pad: GamepadState,
    dir: i8,
    accum_ms: u16,
    repeating: bool,
    soft_drop_held: bool,
    soft_drop_accum_ms: u16,
}

impl DasRepeater {
    const fn new() -> Self {
        Self {
            prev_pad: GamepadState::new(0, 0, 0),
            dir: 0,
            accum_ms: 0,
            repeating: false,
            soft_drop_held: false,
            soft_drop_accum_ms: 0,
        }
    }

    fn clear_held(&mut self) {
        self.dir = 0;
        self.accum_ms = 0;
        self.repeating = false;
        self.soft_drop_held = false;
        self.soft_drop_accum_ms = 0;
    }

    fn latch(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.prev_pad;
        self.prev_pad = pad;
        prev
    }

    fn observe_dirs(&mut self, pad: GamepadState) {
        let new_dir = match (pad.left(), pad.right()) {
            (true, false) => -1,
            (false, true) => 1,
            _ => 0,
        };
        if new_dir != self.dir {
            self.dir = new_dir;
            self.accum_ms = 0;
            self.repeating = false;
        }
        self.soft_drop_held = pad.down();
        if !pad.down() {
            self.soft_drop_accum_ms = 0;
        }
    }

    /// Advances held horizontal DAS/ARR and returns `-1`, `0`, or `+1` when a shift should fire.
    fn step_horizontal(&mut self, dt_ms: u16) -> i8 {
        if self.dir == 0 {
            return 0;
        }
        self.accum_ms = self.accum_ms.saturating_add(dt_ms);
        let threshold = if self.repeating {
            ARR_INTERVAL_MS
        } else {
            DAS_DELAY_MS
        };
        if self.accum_ms >= threshold {
            self.accum_ms -= threshold;
            self.repeating = true;
            self.dir
        } else {
            0
        }
    }

    /// Advances held soft-drop timer and returns `true` when one soft-drop step should fire.
    fn step_soft_drop(&mut self, dt_ms: u16) -> bool {
        if !self.soft_drop_held {
            return false;
        }
        self.soft_drop_accum_ms = self.soft_drop_accum_ms.saturating_add(dt_ms);
        if self.soft_drop_accum_ms >= SOFT_DROP_INTERVAL_MS {
            self.soft_drop_accum_ms -= SOFT_DROP_INTERVAL_MS;
            true
        } else {
            false
        }
    }
}

/// Hardware-blind, zero-heap Badger Fall game session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerFallSession {
    language: LanguageTag,
    seed: u32,
    phase: GamePhase,
    playfield: Playfield,
    bag: BagRandomizer,
    active: ActivePiece,
    ghost: ActivePiece,
    queue: [PieceKind; PREVIEW_QUEUE_LEN],
    hold: Option<PieceKind>,
    hold_used: bool,
    scoreboard: Scoreboard,
    timers: DropTimers,
    repeater: DasRepeater,
    last_now_ms: Option<u64>,
    synth: BadgerFallSynth,
}

impl BadgerFallSession {
    /// Creates a fresh English Badger Fall session with the default deterministic seed.
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a fresh Badger Fall session in `language`.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        Self::with_seed(language, DEFAULT_SEED)
    }

    /// Creates a fresh Badger Fall session in `language` seeded deterministically with `seed`.
    #[must_use]
    pub fn with_seed(language: LanguageTag, seed: u32) -> Self {
        let mut bag = BagRandomizer::new(seed);
        let first = bag.next_piece();
        let queue = [bag.next_piece(), bag.next_piece()];
        let playfield = Playfield::empty();
        let active = ActivePiece::spawn(first);
        let ghost = playfield.ghost_piece(active);
        Self {
            language,
            seed,
            phase: GamePhase::Playing,
            playfield,
            bag,
            active,
            ghost,
            queue,
            hold: None,
            hold_used: false,
            scoreboard: Scoreboard::new(0),
            timers: DropTimers::new(),
            repeater: DasRepeater::new(),
            last_now_ms: None,
            synth: BadgerFallSynth::new(),
        }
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

    /// Read-only access to the 10×20 locked playfield.
    #[must_use]
    pub const fn playfield(&self) -> &Playfield {
        &self.playfield
    }

    /// Test-only mutable access to the playfield (refreshes cached ghost on use).
    #[cfg(test)]
    pub(crate) fn set_test_cell(&mut self, col: usize, row: usize, cell: crate::board::Cell) {
        self.playfield.set_cell(col, row, cell);
        self.sync_ghost();
    }

    /// Currently falling piece.
    #[must_use]
    pub const fn active_piece(&self) -> ActivePiece {
        self.active
    }

    /// Cached landing shadow for the currently falling piece (O(1) read for per-pixel rendering).
    #[must_use]
    pub const fn ghost_piece(&self) -> ActivePiece {
        self.ghost
    }

    /// Upcoming pieces (`queue()[0]` is the immediate next piece).
    #[must_use]
    pub const fn queue(&self) -> &[PieceKind; PREVIEW_QUEUE_LEN] {
        &self.queue
    }

    /// Held piece, if any.
    #[must_use]
    pub const fn hold_piece(&self) -> Option<PieceKind> {
        self.hold
    }

    /// Returns `true` if hold was already used on the current piece.
    #[must_use]
    pub const fn is_hold_locked(&self) -> bool {
        self.hold_used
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

    /// Total rows cleared so far.
    #[must_use]
    pub const fn lines(&self) -> u32 {
        self.scoreboard.lines
    }

    /// Current speed level (`1..=20`).
    #[must_use]
    pub const fn level(&self) -> u16 {
        self.scoreboard.level
    }

    /// Local audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Builds the declarative right-side HUD board from the internal [`Scoreboard`].
    pub(crate) fn hud_sidebar(&self) -> HudSidebarBoard {
        self.scoreboard.hud_sidebar(self.language)
    }

    /// Resets the playfield for a new run while preserving `high_score` and mute preference.
    pub fn restart(&mut self) {
        let best = self.scoreboard.high_score.max(self.scoreboard.score);
        let muted = self.synth.toggle().is_muted();
        let next_seed = self.seed.wrapping_add(0x0001_0003);
        *self = Self::with_seed(self.language, next_seed);
        self.scoreboard.high_score = best;
        if muted {
            self.synth.toggle_mute();
        }
    }

    /// Advances the game deterministically by one [`STEP_INTERVAL_MS`] (`30 ms`) frame.
    pub fn step_tick(&mut self) -> bool {
        self.step_ms(STEP_INTERVAL_MS)
    }

    /// Advances the game simulation by `dt_ms` milliseconds; returns `true` when visible state changed.
    pub fn step_ms(&mut self, dt_ms: u16) -> bool {
        if dt_ms == 0 {
            return false;
        }
        match self.phase {
            GamePhase::Paused | GamePhase::GameOver => false,
            GamePhase::Clearing { mask, remaining_ms } => {
                if dt_ms >= remaining_ms {
                    self.finish_line_clear(mask);
                    true
                } else {
                    self.phase = GamePhase::Clearing {
                        mask,
                        remaining_ms: remaining_ms - dt_ms,
                    };
                    true
                }
            }
            GamePhase::Playing => {
                let mut changed = false;

                let das_shift = self.repeater.step_horizontal(dt_ms);
                if das_shift != 0 && self.try_move(das_shift, 0) {
                    self.synth.play(SoundEffect::Move);
                    changed = true;
                }

                if self.repeater.step_soft_drop(dt_ms) && self.soft_drop_once() {
                    changed = true;
                }

                if self.is_grounded() {
                    self.timers.lock_accum_ms = self.timers.lock_accum_ms.saturating_add(dt_ms);
                    if self.timers.lock_accum_ms >= LOCK_DELAY_MS {
                        self.lock_and_advance(SoundEffect::Lock);
                        changed = true;
                    }
                } else {
                    self.timers.lock_accum_ms = 0;
                    self.timers.gravity_accum_ms =
                        self.timers.gravity_accum_ms.saturating_add(dt_ms);
                    let interval = gravity_interval_ms(self.scoreboard.level);
                    if self.timers.gravity_accum_ms >= interval {
                        self.timers.gravity_accum_ms -= interval;
                        if self.try_move(0, 1) {
                            changed = true;
                        }
                    }
                }

                changed
            }
        }
    }

    fn sync_ghost(&mut self) {
        self.ghost = self.playfield.ghost_piece(self.active);
    }

    fn move_horizontal(&mut self, dc: i8) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        if self.try_move(dc, 0) {
            self.synth.play(SoundEffect::Move);
            true
        } else {
            false
        }
    }

    fn rotate_to(&mut self, target: Rotation) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        if let Some(rotated) = self.playfield.try_rotate(self.active, target) {
            self.active = rotated;
            self.sync_ghost();
            self.timers.reset_lock_if_grounded(self.is_grounded());
            self.synth.play(SoundEffect::Rotate);
            true
        } else {
            false
        }
    }

    fn soft_drop_once(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        if self.try_move(0, 1) {
            self.scoreboard.add_points(1);
            self.timers.gravity_accum_ms = 0;
            self.synth.play(SoundEffect::SoftDrop);
            true
        } else {
            self.lock_and_advance(SoundEffect::Lock);
            true
        }
    }

    fn hard_drop(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        let target = self.ghost;
        let dist = target.row().saturating_sub(self.active.row()).max(0) as u32;
        self.active = target;
        self.scoreboard.add_points(dist.saturating_mul(2));
        self.lock_and_advance(SoundEffect::HardDrop);
        true
    }

    fn hold_swap(&mut self) -> bool {
        if self.phase != GamePhase::Playing || self.hold_used {
            return false;
        }
        let current_kind = self.active.kind();
        let next_kind = match self.hold {
            Some(held) => held,
            None => self.pop_next_piece(),
        };
        self.hold = Some(current_kind);
        self.hold_used = true;
        self.active = ActivePiece::spawn(next_kind);
        self.sync_ghost();
        self.timers.reset();
        self.synth.play(SoundEffect::Hold);
        if !self.playfield.fits(self.active) {
            self.trigger_game_over();
        }
        true
    }

    fn toggle_pause(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                self.synth.pause_bgm();
                self.repeater.clear_held();
                true
            }
            GamePhase::Paused => {
                self.phase = GamePhase::Playing;
                self.synth.resume_bgm();
                true
            }
            GamePhase::Clearing { .. } | GamePhase::GameOver => false,
        }
    }

    fn try_move(&mut self, dc: i8, dr: i8) -> bool {
        let candidate = self.active.shifted(dc, dr);
        if self.playfield.fits(candidate) {
            self.active = candidate;
            if dc != 0 {
                self.sync_ghost();
                self.timers.reset_lock_if_grounded(self.is_grounded());
            }
            true
        } else {
            false
        }
    }

    fn is_grounded(&self) -> bool {
        !self.playfield.fits(self.active.shifted(0, 1))
    }

    fn lock_and_advance(&mut self, lock_sfx: SoundEffect) {
        if !self.playfield.lock_piece(self.active) {
            self.trigger_game_over();
            return;
        }
        let full_mask = self.playfield.find_full_rows();
        if full_mask != 0 {
            let count = full_mask.count_ones() as u8;
            self.phase = GamePhase::Clearing {
                mask: full_mask,
                remaining_ms: LINE_CLEAR_FLASH_MS,
            };
            self.synth.play(SoundEffect::LineClear(count));
        } else {
            self.scoreboard.reset_combo();
            self.synth.play(lock_sfx);
            self.spawn_next();
        }
    }

    fn finish_line_clear(&mut self, mask: u32) {
        let cleared = self.playfield.clear_rows(mask);
        if let Some(new_level) = self.scoreboard.record_clear(cleared) {
            self.synth.set_tempo_level(new_level as u8);
            self.synth.play(SoundEffect::LevelUp);
        }
        self.phase = GamePhase::Playing;
        self.spawn_next();
    }

    fn spawn_next(&mut self) {
        let next = self.pop_next_piece();
        self.active = ActivePiece::spawn(next);
        self.sync_ghost();
        self.hold_used = false;
        self.timers.reset();
        if !self.playfield.fits(self.active) {
            self.trigger_game_over();
        }
    }

    fn pop_next_piece(&mut self) -> PieceKind {
        let next = self.queue[0];
        self.queue[0] = self.queue[1];
        self.queue[1] = self.bag.next_piece();
        next
    }

    fn trigger_game_over(&mut self) {
        self.phase = GamePhase::GameOver;
        self.synth.pause_bgm();
        self.synth.play(SoundEffect::GameOver);
        self.repeater.clear_held();
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        if pad.pad_id() != 0 {
            return false;
        }
        let prev = self.repeater.latch(pad);

        let start_edge = pad.button(10) && !prev.button(10);
        let b1_edge = pad.button(1) && !prev.button(1);
        let b2_edge = pad.button(2) && !prev.button(2);
        let b3_edge = pad.button(3) && !prev.button(3);
        let b4_edge = pad.button(4) && !prev.button(4);
        let r1_edge = pad.button(6) && !prev.button(6);

        if r1_edge {
            self.synth.toggle_mute();
            return true;
        }

        if self.phase == GamePhase::GameOver {
            if start_edge || b3_edge {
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
        self.repeater.observe_dirs(pad);

        if pad.left() && !prev.left() {
            changed |= self.move_horizontal(-1);
        } else if pad.right() && !prev.right() {
            changed |= self.move_horizontal(1);
        }

        if pad.down() && !prev.down() {
            changed |= self.soft_drop_once();
        }

        if (pad.up() && !prev.up()) || b1_edge {
            changed |= self.hard_drop();
            return changed;
        }

        if b3_edge {
            changed |= self.rotate_to(self.active.rotation().cw());
        }
        if b2_edge {
            changed |= self.rotate_to(self.active.rotation().ccw());
        }
        if b4_edge {
            changed |= self.hold_swap();
        }

        changed
    }
}

impl Default for BadgerFallSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerFallSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerFallSession {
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
            AppInput::Enter | AppInput::Char('p' | 'P') => {
                if self.phase == GamePhase::GameOver {
                    self.restart();
                    true
                } else {
                    self.toggle_pause()
                }
            }
            AppInput::Char(' ') => {
                if self.phase == GamePhase::GameOver {
                    self.restart();
                    true
                } else {
                    self.hard_drop()
                }
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => self.move_horizontal(-1),
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => self.move_horizontal(1),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => self.soft_drop_once(),
            AppInput::ArrowUp | AppInput::Char('w' | 'W' | 'x' | 'X') => {
                self.rotate_to(self.active.rotation().cw())
            }
            AppInput::Char('z' | 'Z' | 'q' | 'Q') => self.rotate_to(self.active.rotation().ccw()),
            AppInput::Char('c' | 'C' | 'h' | 'H') => self.hold_swap(),
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.repeater.clear_held();
    }

    fn handle_confirm(&mut self) -> bool {
        if self.phase == GamePhase::GameOver {
            self.restart();
            true
        } else if self.phase == GamePhase::Paused {
            self.toggle_pause()
        } else {
            self.rotate_to(self.active.rotation().cw())
        }
    }
}
