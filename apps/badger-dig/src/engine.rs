//! Core subterranean action-puzzle simulation (`BadgerDigSession`) implementing
//! [`ArcadeGame`] and [`AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, Color, GamepadState, HudMetric, HudSidebarBoard, HudText, TickEffect,
    HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::cave::{
    load_cave, BadgerState, CaveBug, CaveGrid, Direction, Tile, CAVE_COLS, CAVE_COUNT, CAVE_ROWS,
    MAX_BUGS,
};
use crate::sound::{BadgerDigSynth, SoundEffect, SoundToggle};

/// Base simulation tick interval in milliseconds.
pub const STEP_INTERVAL_MS: u16 = 110;

const STARTING_LIVES: u8 = 3;
const CAVE_CLEAR_MS: u16 = 1_400;
const MAX_TICK_DT_MS: u16 = 220;
const DIAMOND_POINTS: u32 = 100;
const BUG_CRUSH_POINTS: u32 = 150;
const CAVE_CLEAR_BASE_POINTS: u32 = 500;

const ACCENT_CYAN: Color = Color::rgb(0x28, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x1E);
const ACCENT_AMBER: Color = Color::rgb(0xFF, 0x9C, 0x38);

/// High-level lifecycle phase of [`BadgerDigSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Active subterranean digging and gem collection.
    Playing,
    /// Brief celebration pause after entering the open exit before loading the next cave.
    CaveClear { remaining_ms: u16 },
    /// Gameplay paused by the player (`Start` / `P`).
    Paused,
    /// All lives exhausted; awaiting restart (`Confirm` / `Start` / `Enter`).
    GameOver,
}

/// Effective simulation step interval (ms) for `cave`, speeding up gently after each 4-cave cycle.
#[must_use]
pub const fn cave_step_interval_ms(cave: u8) -> u16 {
    let cycle = cave.saturating_sub(1) / CAVE_COUNT;
    let reduction = (cycle as u16).saturating_mul(10);
    let raw = STEP_INTERVAL_MS.saturating_sub(reduction);
    if raw < 70 {
        70
    } else {
        raw
    }
}

/// Gamepad edge-detector and held-direction tracker.
#[derive(Clone, Copy, Debug)]
struct PadInputTracker {
    prev_pad: GamepadState,
    held_dir: Option<Direction>,
    moved_this_step: bool,
    connected_mask: u8,
}

impl PadInputTracker {
    const fn new() -> Self {
        Self {
            prev_pad: GamepadState::new(0, 0, 0),
            held_dir: None,
            moved_this_step: false,
            connected_mask: 0,
        }
    }

    fn clear_held(&mut self) {
        self.held_dir = None;
        self.moved_this_step = false;
    }

    fn latch(&mut self, pad: GamepadState) -> GamepadState {
        let prev = self.prev_pad;
        self.prev_pad = pad;
        prev
    }

    fn observe_dirs(&mut self, pad: GamepadState) {
        self.held_dir = if pad.up() {
            Some(Direction::Up)
        } else if pad.down() {
            Some(Direction::Down)
        } else if pad.left() {
            Some(Direction::Left)
        } else if pad.right() {
            Some(Direction::Right)
        } else {
            None
        };
    }
}

/// Hardware-blind, zero-heap Badger Dig game session implementing [`ArcadeGame`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerDigSession {
    language: LanguageTag,
    phase: GamePhase,
    cave: u8,
    score: u32,
    gems_collected: u8,
    gems_required: u8,
    lives: u8,
    grid: CaveGrid,
    badger: BadgerState,
    bugs: [Option<CaveBug>; MAX_BUGS],
    anim_tick: u32,
    step_accum_ms: u16,
    pad: PadInputTracker,
    last_now_ms: Option<u64>,
    synth: BadgerDigSynth,
}

impl BadgerDigSession {
    /// Creates a fresh English Badger Dig session starting at Cave 1.
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Creates a fresh Badger Dig session in `language` starting at Cave 1.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        let loaded = load_cave(1);
        Self {
            language,
            phase: GamePhase::Playing,
            cave: 1,
            score: 0,
            gems_collected: 0,
            gems_required: loaded.gems_required,
            lives: STARTING_LIVES,
            grid: loaded.grid,
            badger: loaded.badger,
            bugs: loaded.bugs,
            anim_tick: 0,
            step_accum_ms: 0,
            pad: PadInputTracker::new(),
            last_now_ms: None,
            synth: BadgerDigSynth::new(),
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

    /// Current score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score
    }

    /// Current 1-based cave number.
    #[must_use]
    pub const fn cave(&self) -> u8 {
        self.cave
    }

    /// Diamonds collected in the current cave.
    #[must_use]
    pub const fn gems_collected(&self) -> u8 {
        self.gems_collected
    }

    /// Diamonds required to unlock the exit in the current cave.
    #[must_use]
    pub const fn gems_required(&self) -> u8 {
        self.gems_required
    }

    /// Remaining lives.
    #[must_use]
    pub const fn lives(&self) -> u8 {
        self.lives
    }

    /// Read-only view of the current 20×14 cave grid.
    #[must_use]
    pub const fn grid(&self) -> &CaveGrid {
        &self.grid
    }

    /// Current badger position and facing direction.
    #[must_use]
    pub const fn badger(&self) -> BadgerState {
        self.badger
    }

    /// Active patrolling cave bugs.
    #[must_use]
    pub const fn bugs(&self) -> &[Option<CaveBug>; MAX_BUGS] {
        &self.bugs
    }

    /// Monotonic simulation step counter used for animations.
    #[must_use]
    pub const fn anim_tick(&self) -> u32 {
        self.anim_tick
    }

    /// Current local audio mute state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.synth.toggle()
    }

    /// Resets the session to Cave 1 with 3 lives and 0 score while preserving mute preference.
    pub fn restart(&mut self) {
        let muted = self.synth.toggle().is_muted();
        let connected = self.pad.connected_mask;
        *self = Self::with_language(self.language);
        self.pad.connected_mask = connected;
        if muted {
            self.synth.toggle_mute();
        }
    }

    /// Builds the declarative right-side HUD sidebar (`SCORE`, `GEMS`, `CAVE`, `LIVES`).
    pub(crate) fn hud_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language == LanguageTag::DE;

        let score_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "PUNKTE" } else { "SCORE" }),
            HudText::from_u32_6(self.score),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        let gems_color = if self.gems_collected >= self.gems_required {
            ACCENT_GOLD
        } else {
            ACCENT_CYAN
        };
        let gems_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "JUWELEN" } else { "GEMS" }),
            HudText::from_args(format_args!(
                "{:02}/{:02}",
                self.gems_collected, self.gems_required
            )),
            HUD_LABEL,
            gems_color,
        );

        let cave_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "HOEHLE" } else { "CAVE" }),
            HudText::from_u16_2(u16::from(self.cave)),
            HUD_LABEL,
            ACCENT_AMBER,
        )
        .with_dim_leading_zeros();

        let lives_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "LEBEN" } else { "LIVES" }),
            HudText::from_u16_2(u16::from(self.lives)),
            HUD_LABEL,
            HUD_VALUE,
        )
        .with_dim_leading_zeros();

        HudSidebarBoard::new(
            HudText::from_str_lossy("BADGER DIG"),
            [None; MAX_HUD_SIDEBAR_ROWS],
            ACCENT_AMBER,
        )
        .with_metric(score_metric)
        .with_metric(gems_metric)
        .with_metric(cave_metric)
        .with_metric(lives_metric)
    }

    /// Advances the simulation deterministically by one fixed tick (`STEP_INTERVAL_MS`).
    pub fn step_tick(&mut self) -> bool {
        match self.phase {
            GamePhase::Paused | GamePhase::GameOver => false,
            GamePhase::CaveClear { remaining_ms } => {
                let step = cave_step_interval_ms(self.cave);
                if step >= remaining_ms {
                    self.advance_to_next_cave();
                } else {
                    self.phase = GamePhase::CaveClear {
                        remaining_ms: remaining_ms - step,
                    };
                }
                self.anim_tick = self.anim_tick.wrapping_add(1);
                true
            }
            GamePhase::Playing => {
                self.anim_tick = self.anim_tick.wrapping_add(1);

                if !self.pad.moved_this_step {
                    if let Some(dir) = self.pad.held_dir {
                        let _ = self.try_move_badger(dir);
                    }
                }
                self.pad.moved_this_step = false;

                if self.phase != GamePhase::Playing {
                    return true;
                }

                self.step_boulder_physics();
                if self.phase != GamePhase::Playing {
                    return true;
                }

                if self.anim_tick % 2 == 0 {
                    self.step_bugs();
                }

                true
            }
        }
    }

    /// Advances the simulation by `dt_ms` milliseconds; returns `true` when visible state changed.
    pub fn step_ms(&mut self, dt_ms: u16) -> bool {
        if dt_ms == 0 {
            return false;
        }
        match self.phase {
            GamePhase::Paused | GamePhase::GameOver => false,
            GamePhase::CaveClear { remaining_ms } => {
                if dt_ms >= remaining_ms {
                    self.advance_to_next_cave();
                } else {
                    self.phase = GamePhase::CaveClear {
                        remaining_ms: remaining_ms - dt_ms,
                    };
                }
                self.anim_tick = self.anim_tick.wrapping_add(1);
                true
            }
            GamePhase::Playing => {
                self.step_accum_ms = self.step_accum_ms.saturating_add(dt_ms);
                let interval = cave_step_interval_ms(self.cave);
                let mut changed = false;
                while self.step_accum_ms >= interval && self.phase == GamePhase::Playing {
                    self.step_accum_ms -= interval;
                    changed |= self.step_tick();
                }
                changed
            }
        }
    }

    fn load_current_cave(&mut self) {
        let loaded = load_cave(self.cave);
        self.grid = loaded.grid;
        self.badger = loaded.badger;
        self.bugs = loaded.bugs;
        self.gems_collected = 0;
        self.gems_required = loaded.gems_required;
        self.step_accum_ms = 0;
        self.pad.clear_held();
        self.synth.set_tempo_cave(self.cave);
    }

    fn advance_to_next_cave(&mut self) {
        self.cave = self.cave.saturating_add(1);
        self.phase = GamePhase::Playing;
        self.load_current_cave();
        self.synth.resume_bgm();
    }

    fn try_move_badger(&mut self, dir: Direction) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        self.badger = self.badger.with_facing(dir);

        let (dc, dr) = dir.delta();
        let nc = self.badger.col() as i32 + i32::from(dc);
        let nr = self.badger.row() as i32 + i32::from(dr);
        if nc < 0 || nr < 0 || nc >= CAVE_COLS as i32 || nr >= CAVE_ROWS as i32 {
            return false;
        }
        let nc = nc as usize;
        let nr = nr as usize;

        if self.bug_at(nc, nr).is_some() {
            self.lose_life();
            return true;
        }

        match self.grid.tile(nc, nr) {
            Tile::Empty => {
                self.badger = self.badger.moved(nc as u8, nr as u8, dir);
                true
            }
            Tile::Dirt => {
                self.grid.set_tile(nc, nr, Tile::Empty);
                self.badger = self.badger.moved(nc as u8, nr as u8, dir);
                self.synth.play(SoundEffect::Dig);
                true
            }
            Tile::Diamond => {
                self.grid.set_tile(nc, nr, Tile::Empty);
                self.badger = self.badger.moved(nc as u8, nr as u8, dir);
                self.collect_diamond();
                true
            }
            Tile::Boulder => {
                if dr != 0 || self.grid.is_falling(nc, nr) {
                    return false;
                }
                let beyond_c = nc as i32 + i32::from(dc);
                if beyond_c < 0 || beyond_c >= CAVE_COLS as i32 {
                    return false;
                }
                let beyond_c = beyond_c as usize;
                if self.grid.tile(beyond_c, nr) == Tile::Empty
                    && self.bug_at(beyond_c, nr).is_none()
                {
                    self.grid.set_tile(beyond_c, nr, Tile::Boulder);
                    self.grid.set_tile(nc, nr, Tile::Empty);
                    self.badger = self.badger.moved(nc as u8, nr as u8, dir);
                    self.synth.play(SoundEffect::BoulderThud);
                    true
                } else {
                    false
                }
            }
            Tile::ExitOpen => {
                self.badger = self.badger.moved(nc as u8, nr as u8, dir);
                let bonus = CAVE_CLEAR_BASE_POINTS.saturating_mul(u32::from(self.cave));
                self.score = self.score.saturating_add(bonus);
                self.phase = GamePhase::CaveClear {
                    remaining_ms: CAVE_CLEAR_MS,
                };
                self.pad.clear_held();
                self.synth.play(SoundEffect::CaveClear);
                true
            }
            Tile::SteelWall | Tile::BrickWall | Tile::ExitClosed => false,
        }
    }

    fn collect_diamond(&mut self) {
        self.gems_collected = self.gems_collected.saturating_add(1);
        self.score = self.score.saturating_add(DIAMOND_POINTS);
        if self.gems_collected == self.gems_required {
            self.grid.open_exit();
            self.synth.play(SoundEffect::ExitOpen);
        } else {
            self.synth.play(SoundEffect::Diamond);
        }
    }

    fn lose_life(&mut self) {
        self.lives = self.lives.saturating_sub(1);
        if self.lives == 0 {
            self.phase = GamePhase::GameOver;
            self.pad.clear_held();
            self.synth.pause_bgm();
            self.synth.play(SoundEffect::GameOver);
        } else {
            self.synth.play(SoundEffect::Hurt);
            self.load_current_cave();
        }
    }

    fn restart_current_cave(&mut self) -> bool {
        if self.phase != GamePhase::Playing {
            return false;
        }
        self.lose_life();
        true
    }

    fn toggle_pause(&mut self) -> bool {
        match self.phase {
            GamePhase::Playing => {
                self.phase = GamePhase::Paused;
                self.pad.clear_held();
                self.synth.pause_bgm();
                true
            }
            GamePhase::Paused => {
                self.phase = GamePhase::Playing;
                self.synth.resume_bgm();
                true
            }
            GamePhase::CaveClear { .. } | GamePhase::GameOver => false,
        }
    }

    fn step_boulder_physics(&mut self) {
        let mut moved_mask = [0u32; CAVE_ROWS];
        let mut thud_played = false;

        for row in (1..CAVE_ROWS - 1).rev() {
            for col in 1..CAVE_COLS - 1 {
                if (moved_mask[row] & (1u32 << col)) != 0 {
                    continue;
                }
                let tile = self.grid.tile(col, row);
                if !tile.is_falling_object() {
                    continue;
                }

                let was_falling = self.grid.is_falling(col, row);
                let below_row = row + 1;

                // Direct fall check
                if self.badger.col() == col && self.badger.row() == below_row {
                    if was_falling {
                        self.lose_life();
                        return;
                    }
                    continue;
                }

                if let Some(bug_idx) = self.bug_at(col, below_row) {
                    if was_falling {
                        self.bugs[bug_idx] = None;
                        self.grid.set_tile(col, row, Tile::Empty);
                        self.grid.set_tile(col, below_row, Tile::Diamond);
                        moved_mask[below_row] |= 1u32 << col;
                        self.score = self.score.saturating_add(BUG_CRUSH_POINTS);
                        self.synth.play(SoundEffect::EnemyCrush);
                    }
                    continue;
                }

                if self.grid.tile(col, below_row) == Tile::Empty {
                    self.grid.set_tile(col, row, Tile::Empty);
                    self.grid.set_tile(col, below_row, tile);
                    self.grid.set_falling(col, below_row, true);
                    moved_mask[below_row] |= 1u32 << col;
                    continue;
                }

                // Landed on something solid
                if was_falling {
                    self.grid.set_falling(col, row, false);
                    if !thud_played {
                        self.synth.play(SoundEffect::BoulderThud);
                        thud_played = true;
                    }
                }

                // Roll off rounded surfaces (Boulder, Diamond, BrickWall) when stationary below
                let below_tile = self.grid.tile(col, below_row);
                if below_tile.is_rounded() && !self.grid.is_falling(col, below_row) {
                    if self.can_roll_to(col - 1, row) {
                        self.grid.set_tile(col, row, Tile::Empty);
                        self.grid.set_tile(col - 1, row, tile);
                        self.grid.set_falling(col - 1, row, true);
                        moved_mask[row] |= 1u32 << (col - 1);
                    } else if self.can_roll_to(col + 1, row) {
                        self.grid.set_tile(col, row, Tile::Empty);
                        self.grid.set_tile(col + 1, row, tile);
                        self.grid.set_falling(col + 1, row, true);
                        moved_mask[row] |= 1u32 << (col + 1);
                    }
                }
            }
        }
    }

    fn can_roll_to(&self, side_col: usize, row: usize) -> bool {
        if side_col == 0 || side_col >= CAVE_COLS - 1 || row + 1 >= CAVE_ROWS {
            return false;
        }
        self.is_vacant_empty(side_col, row) && self.is_vacant_empty(side_col, row + 1)
    }

    fn is_vacant_empty(&self, col: usize, row: usize) -> bool {
        self.grid.tile(col, row) == Tile::Empty
            && !(self.badger.col() == col && self.badger.row() == row)
            && self.bug_at(col, row).is_none()
    }

    fn step_bugs(&mut self) {
        for idx in 0..MAX_BUGS {
            let Some(bug) = self.bugs[idx] else {
                continue;
            };
            let candidates = [
                bug.dir(),
                bug.dir().turn_right(),
                bug.dir().turn_left(),
                bug.dir().opposite(),
            ];
            for dir in candidates {
                let (dc, dr) = dir.delta();
                let nc = bug.col() as i32 + i32::from(dc);
                let nr = bug.row() as i32 + i32::from(dr);
                if nc <= 0
                    || nr <= 0
                    || nc >= (CAVE_COLS - 1) as i32
                    || nr >= (CAVE_ROWS - 1) as i32
                {
                    continue;
                }
                let nc = nc as usize;
                let nr = nr as usize;
                if self.grid.tile(nc, nr) != Tile::Empty {
                    continue;
                }
                if self.bug_at_excluding(nc, nr, idx) {
                    continue;
                }
                self.bugs[idx] = Some(bug.moved(nc as u8, nr as u8, dir));
                if self.badger.col() == nc && self.badger.row() == nr {
                    self.lose_life();
                    return;
                }
                break;
            }
        }
    }

    fn bug_at(&self, col: usize, row: usize) -> Option<usize> {
        for (i, slot) in self.bugs.iter().enumerate() {
            if let Some(bug) = slot {
                if bug.col() == col && bug.row() == row {
                    return Some(i);
                }
            }
        }
        None
    }

    fn bug_at_excluding(&self, col: usize, row: usize, exclude_idx: usize) -> bool {
        for (i, slot) in self.bugs.iter().enumerate() {
            if i == exclude_idx {
                continue;
            }
            if let Some(bug) = slot {
                if bug.col() == col && bug.row() == row {
                    return true;
                }
            }
        }
        false
    }

    fn handle_gamepad(&mut self, pad: GamepadState) -> bool {
        if pad.pad_id() != 0 {
            return false;
        }
        let prev = self.pad.latch(pad);

        let start_edge = pad.button(10) && !prev.button(10);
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

        self.pad.observe_dirs(pad);

        if self.phase != GamePhase::Playing {
            return false;
        }

        if b4_edge {
            return self.restart_current_cave();
        }

        let edge_dir = if pad.up() && !prev.up() {
            Some(Direction::Up)
        } else if pad.down() && !prev.down() {
            Some(Direction::Down)
        } else if pad.left() && !prev.left() {
            Some(Direction::Left)
        } else if pad.right() && !prev.right() {
            Some(Direction::Right)
        } else {
            None
        };

        if let Some(dir) = edge_dir {
            self.pad.moved_this_step = true;
            return self.try_move_badger(dir);
        }

        false
    }

    #[cfg(test)]
    pub(crate) fn set_test_tile(&mut self, col: usize, row: usize, tile: Tile) {
        self.grid.set_tile(col, row, tile);
    }

    #[cfg(test)]
    pub(crate) fn set_test_badger(&mut self, col: u8, row: u8, facing: Direction) {
        self.badger = BadgerState::new(col, row, facing);
    }

    #[cfg(test)]
    pub(crate) fn clear_test_bugs(&mut self) {
        self.bugs = [None; MAX_BUGS];
    }

    #[cfg(test)]
    pub(crate) fn set_test_bug(&mut self, idx: usize, bug: Option<CaveBug>) {
        if idx < MAX_BUGS {
            self.bugs[idx] = bug;
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_gems_required(&mut self, required: u8) {
        self.gems_required = required;
    }
}

impl Default for BadgerDigSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerDigSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerDigSession {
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
            AppInput::Char('r' | 'R') => self.restart_current_cave(),
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.try_move_badger(Direction::Up),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                self.try_move_badger(Direction::Down)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                self.try_move_badger(Direction::Left)
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                self.try_move_badger(Direction::Right)
            }
            _ => false,
        }
    }

    fn suspend_clock(&mut self) {
        self.last_now_ms = None;
        self.pad.clear_held();
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        self.pad.connected_mask = mask;
    }

    fn handle_confirm(&mut self) -> bool {
        match self.phase {
            GamePhase::GameOver => {
                self.restart();
                true
            }
            GamePhase::Paused => self.toggle_pause(),
            GamePhase::Playing | GamePhase::CaveClear { .. } => false,
        }
    }
}
