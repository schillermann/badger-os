//! Deterministic, tick-driven Badger Maze game state machine (`#![no_std]`, zero-heap).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{AppInput, ArcadeGame, TickEffect};

use crate::ghost::{ChaseContext, Ghost, GhostMode, LcgRng, PowerState, WaveMode};
use crate::highscore::{
    HighScoreEntry, HighScoreTable, LiveLeaderboard, NameEntryState, PlayerName,
};
use crate::maze::{
    Direction, EatenPellet, MazeLayout, PelletField, SubPos, FRUIT_TILE, PLAYER_SPAWN,
};
use crate::sound::{AmbienceMode, BadgerMazeSynth, SoundEffect, SoundToggle};
use crate::ui::BadgerMazeStrings;

/// Game logic step period in milliseconds (`40 Hz`).
pub const STEP_INTERVAL_MS: u64 = 25;
/// Initial lives at the start of a new game.
pub const INITIAL_LIVES: u8 = 3;
/// Maximum lives including extra-life bonus.
pub const MAX_LIVES: u8 = 5;
/// Score threshold awarding one extra life.
pub const EXTRA_LIFE_SCORE: u32 = 10_000;
/// Tactile action ID starting a fresh game.
pub const ACTION_NEW_GAME: u16 = 1;
/// Tactile action ID toggling local Badger Maze sound output.
pub const ACTION_TOGGLE_MUTE: u16 = 2;

const READY_TICKS: u16 = 48; // ~1.2 s
const DYING_TICKS: u16 = 44; // ~1.1 s
const LEVEL_CLEAR_TICKS: u16 = 60; // ~1.5 s
const FRUIT_DURATION_TICKS: u16 = 360; // 9.0 s
const HIT_RADIUS_SQ: u32 = 100; // 10 px center-to-center
/// Post-center cornering forgiveness window in surface pixels (`4 px` = `50 ms` at `2 px/tick`),
/// matching classic arcade Badger Maze turn responsiveness without clipping walls or skipping pellets.
const CORNER_FORGIVENESS_PX: i16 = 4;

/// High-level lifecycle phase of [`BadgerMazeSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Brief "READY!" countdown before active play (any direction key starts immediately).
    Ready { ticks_left: u16 },
    /// Active arcade gameplay.
    Playing,
    /// Short Badger Maze death animation before respawning or ending the game.
    Dying { ticks_left: u16 },
    /// Celebratory pause after clearing every pellet in the current level.
    LevelClear { ticks_left: u16 },
    /// Qualifying high score achieved on game over; player enters their name for the Hall of Fame.
    NameEntry,
    /// All lives exhausted; displays the Hall of Fame and awaits restart (`Enter`, `R`, or Start).
    GameOver,
}

/// Domain classification of the active pursuit/power state displayed in the UI sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMode {
    Power,
    Scatter,
    Chase,
}

/// Domain status banner classification rendered in the bottom status strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusKind {
    Ready,
    Playing,
    Power,
    Dying,
    LevelClear,
    NameEntry,
    GameOver,
}

/// Optional timed bonus cherry sitting below the ghost house.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BonusFruit {
    ticks_left: u16,
    points: u32,
}

impl BonusFruit {
    const fn active(ticks_left: u16, points: u32) -> Self {
        Self { ticks_left, points }
    }

    const fn tick(self) -> Option<Self> {
        if self.ticks_left <= 1 {
            None
        } else {
            Some(Self::active(self.ticks_left - 1, self.points))
        }
    }

    /// Remaining active ticks before the bonus fruit disappears.
    #[must_use]
    pub const fn ticks_left(self) -> u16 {
        self.ticks_left
    }

    /// Score awarded when Badger Maze eats this bonus fruit.
    #[must_use]
    pub const fn points(self) -> u32 {
        self.points
    }
}

/// Badger Maze actor position and buffered steering state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlayerActor {
    pos: SubPos,
    dir: Direction,
    desired: Direction,
}

impl PlayerActor {
    const fn spawned() -> Self {
        Self {
            pos: PLAYER_SPAWN.center_px(),
            dir: Direction::Left,
            desired: Direction::Left,
        }
    }

    fn steer_immediately(&mut self, dir: Direction, layout: MazeLayout) {
        self.desired = dir;
        if layout.can_player_move(self.pos.tile(), dir) {
            self.dir = dir;
        }
    }

    fn queue(&mut self, dir: Direction) -> bool {
        let changed = self.desired != dir;
        self.desired = dir;
        changed
    }

    fn advance(&mut self, layout: MazeLayout) -> bool {
        if self.desired == self.dir.opposite() {
            if !self.pos.is_tile_center() || layout.can_player_move(self.pos.tile(), self.desired) {
                self.dir = self.desired;
            }
        } else if self.desired != self.dir {
            let tile = self.pos.tile();
            if self.pos.is_tile_center() {
                if layout.can_player_move(tile, self.desired) {
                    self.dir = self.desired;
                }
            } else {
                let center = tile.center_px();
                let overshoot = (self.pos.x() - center.x()) * self.dir.dx()
                    + (self.pos.y() - center.y()) * self.dir.dy();
                if overshoot > 0
                    && overshoot <= CORNER_FORGIVENESS_PX
                    && layout.can_player_move(tile, self.desired)
                {
                    self.pos = center;
                    self.dir = self.desired;
                }
            }
        }

        if self.pos.is_tile_center() && !layout.can_player_move(self.pos.tile(), self.dir) {
            return false;
        }

        self.pos = self.pos.advance(self.dir, 2);
        self.pos.is_tile_center()
    }
}

/// Cohesive Hall-of-Fame table, active name-entry picker, remembered name, highlight rank, and
/// SD-save dirty flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct HallOfFame {
    table: HighScoreTable,
    entry: NameEntryState,
    last_name: Option<PlayerName>,
    last_rank: Option<usize>,
    dirty: bool,
}

impl HallOfFame {
    const fn from_table(table: HighScoreTable) -> Self {
        Self {
            table,
            entry: NameEntryState::new(),
            last_name: None,
            last_rank: None,
            dirty: false,
        }
    }

    const fn with_last_name(self, last_name: Option<PlayerName>) -> Self {
        Self { last_name, ..self }
    }

    const fn for_new_game(self) -> Self {
        Self {
            table: self.table,
            entry: NameEntryState::new(),
            last_name: self.last_name,
            last_rank: None,
            dirty: self.dirty,
        }
    }

    fn begin_entry(&mut self) {
        self.entry = match self.last_name {
            Some(name) => NameEntryState::from_player_name(name),
            None => NameEntryState::new(),
        };
        self.last_rank = None;
    }

    fn cancel(&mut self) {
        self.last_rank = None;
    }

    fn commit(&mut self, score: u32, level: u16) -> Option<usize> {
        let name = self.entry.to_player_name();
        self.last_name = Some(name);
        let rank = self.table.insert(HighScoreEntry::new(name, score, level));
        self.last_rank = rank;
        if rank.is_some() {
            self.dirty = true;
        }
        rank
    }
}

/// Cohesive score, high-score, level, lives, and Hall-of-Fame tracker (5 attributes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scoreboard {
    score: u32,
    high_score: u32,
    level: u16,
    lives: u8,
    hall: HallOfFame,
}

impl Scoreboard {
    const fn fresh(high_score: u32, hall: HallOfFame) -> Self {
        let table_top = hall.table.top_score();
        let best = if table_top > high_score {
            table_top
        } else {
            high_score
        };
        Self {
            score: 0,
            high_score: best,
            level: 1,
            lives: INITIAL_LIVES,
            hall,
        }
    }

    /// Awards `points`, returning `true` on the exact crossing of [`EXTRA_LIFE_SCORE`].
    fn award(&mut self, points: u32) -> bool {
        let prev = self.score;
        self.score = self.score.saturating_add(points);
        if self.score > self.high_score {
            self.high_score = self.score;
        }
        if prev < EXTRA_LIFE_SCORE && self.score >= EXTRA_LIFE_SCORE {
            if self.lives < MAX_LIVES {
                self.lives += 1;
            }
            return true;
        }
        false
    }
}

/// Active power-pellet state pairing remaining ticks with the ghost-eat combo counter so an
/// inactive power mode can never hold a stale combo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PowerMode {
    ticks_left: u16,
    combo: u8,
}

impl PowerMode {
    const fn for_level(level: u16) -> Self {
        let reduction = level.saturating_sub(1).saturating_mul(36);
        let base = 280u16.saturating_sub(reduction);
        Self {
            ticks_left: if base < 80 { 80 } else { base },
            combo: 0,
        }
    }

    const fn tick(self) -> Option<Self> {
        if self.ticks_left <= 1 {
            None
        } else {
            Some(Self {
                ticks_left: self.ticks_left - 1,
                combo: self.combo,
            })
        }
    }

    fn next_ghost_points(&mut self) -> u32 {
        let shift = u32::from(self.combo.min(3));
        self.combo = self.combo.saturating_add(1);
        200u32 << shift
    }
}

/// Global Scatter ↔ Chase wave state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GhostWave {
    Scatter { ticks: u16 },
    Chase { ticks: u16 },
}

impl GhostWave {
    const fn initial() -> Self {
        Self::Scatter { ticks: 0 }
    }

    const fn mode(self) -> WaveMode {
        match self {
            Self::Scatter { .. } => WaveMode::Scatter,
            Self::Chase { .. } => WaveMode::Chase,
        }
    }

    /// Advances one tick; returns `true` if a wave transition occurred (ghosts should reverse).
    fn tick(&mut self) -> bool {
        match self {
            Self::Scatter { ticks } => {
                *ticks = ticks.saturating_add(1);
                if *ticks >= 280 {
                    *self = Self::Chase { ticks: 0 };
                    return true;
                }
            }
            Self::Chase { ticks } => {
                *ticks = ticks.saturating_add(1);
                if *ticks >= 800 {
                    *self = Self::Scatter { ticks: 0 };
                    return true;
                }
            }
        }
        false
    }
}

/// Cohesive wave, power-mode, bonus fruit, and deterministic RNG state.
#[derive(Clone, Copy, Debug)]
struct Director {
    wave: GhostWave,
    power: Option<PowerMode>,
    fruit: Option<BonusFruit>,
    rng: LcgRng,
}

impl Director {
    const fn initial() -> Self {
        Self {
            wave: GhostWave::initial(),
            power: None,
            fruit: None,
            rng: LcgRng::new(0x5041_434D),
        }
    }

    const fn power_state(&self) -> PowerState {
        if self.power.is_some() {
            PowerState::Frightened
        } else {
            PowerState::Normal
        }
    }

    const fn frightened_ticks(&self) -> u16 {
        match self.power {
            Some(p) => p.ticks_left,
            None => 0,
        }
    }

    fn reset_for_life(&mut self) {
        self.wave = GhostWave::initial();
        self.power = None;
        self.fruit = None;
    }
}

/// Monotonic tick pacing anchor and animation frame counter.
#[derive(Clone, Copy, Debug)]
struct GameClock {
    ticks: u32,
    last_ms: Option<u64>,
}

impl GameClock {
    const fn new() -> Self {
        Self {
            ticks: 0,
            last_ms: None,
        }
    }

    fn suspend(&mut self) {
        self.last_ms = None;
    }

    fn anchor(&mut self, now_ms: u64) {
        self.last_ms = Some(now_ms);
    }

    fn bump(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
    }

    fn steps_due(&mut self, now_ms: u64) -> u64 {
        let Some(prev) = self.last_ms else {
            self.last_ms = Some(now_ms);
            return 1;
        };
        let elapsed = now_ms.saturating_sub(prev);
        let steps = (elapsed / STEP_INTERVAL_MS).min(4);
        if steps > 0 {
            self.last_ms = Some(if elapsed >= STEP_INTERVAL_MS * 4 {
                now_ms
            } else {
                prev.saturating_add(steps * STEP_INTERVAL_MS)
            });
        }
        steps
    }
}

/// Complete maze simulation state (strictly 5 cohesive attributes).
#[derive(Clone, Copy, Debug)]
struct MazeWorld {
    pellets: PelletField,
    player: PlayerActor,
    ghosts: [Ghost; 4],
    phase: GamePhase,
    director: Director,
}

impl MazeWorld {
    const fn initial() -> Self {
        Self {
            pellets: PelletField::initial(),
            player: PlayerActor::spawned(),
            ghosts: Ghost::squad(1),
            phase: GamePhase::Ready {
                ticks_left: READY_TICKS,
            },
            director: Director::initial(),
        }
    }

    fn reset_actors_for_life(&mut self, level: u16) {
        self.player = PlayerActor::spawned();
        self.ghosts = Ghost::squad(level);
        self.director.reset_for_life();
        self.phase = GamePhase::Ready {
            ticks_left: READY_TICKS,
        };
    }
}

/// Snapshot of every field reflected in [`crate::BadgerMazeUi`] so [`BadgerMazeSession::tick_effect`]
/// can distinguish pure [`TickEffect::MediaOnly`] animation frames from UI text updates (4 fields).
#[derive(Clone, Copy, PartialEq, Eq)]
struct UiSnapshot {
    score: Scoreboard,
    remaining_pellets: u16,
    play_mode: PlayMode,
    status: StatusKind,
}

/// Per-gamepad rising-edge button & D-pad tracker across up to 4 connected USB controllers.
#[derive(Clone, Copy, Debug)]
struct GamepadEdgeTracker {
    prev_buttons: [u16; badger_compositor::MAX_GAMEPADS],
    prev_dirs: [u8; badger_compositor::MAX_GAMEPADS],
}

impl GamepadEdgeTracker {
    const fn new() -> Self {
        Self {
            prev_buttons: [0; badger_compositor::MAX_GAMEPADS],
            prev_dirs: [0; badger_compositor::MAX_GAMEPADS],
        }
    }

    fn rising_edges(&mut self, state: badger_compositor::GamepadState) -> (u16, u8) {
        let idx = usize::from(state.pad_id());
        if idx >= self.prev_buttons.len() {
            return (0, 0);
        }
        let buttons = state.buttons();
        let dirs = state.dirs();
        let newly_pressed = buttons & !self.prev_buttons[idx];
        let newly_dirs = dirs & !self.prev_dirs[idx];
        self.prev_buttons[idx] = buttons;
        self.prev_dirs[idx] = dirs;
        (newly_pressed, newly_dirs)
    }
}

/// Session preferences & per-pad button state (2 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct SessionPrefs {
    language: LanguageTag,
    pads: GamepadEdgeTracker,
}

/// Complete, zero-heap Badger Maze game session (strictly 5 cohesive attributes, `Copy`,
/// deterministic).
#[derive(Clone, Copy, Debug)]
pub struct BadgerMazeSession {
    world: MazeWorld,
    score: Scoreboard,
    clock: GameClock,
    synth: BadgerMazeSynth,
    prefs: SessionPrefs,
}

impl BadgerMazeSession {
    const fn fresh(
        high_score: u32,
        hall: HallOfFame,
        language: LanguageTag,
        sound: SoundToggle,
        pads: GamepadEdgeTracker,
    ) -> Self {
        Self {
            world: MazeWorld::initial(),
            score: Scoreboard::fresh(high_score, hall),
            clock: GameClock::new(),
            synth: BadgerMazeSynth::with_intro(sound),
            prefs: SessionPrefs { language, pads },
        }
    }

    /// Starts a fresh Badger Maze session in `language` preloaded with persisted `high_scores`.
    #[must_use]
    pub const fn with_language_and_high_scores(
        language: LanguageTag,
        high_scores: HighScoreTable,
    ) -> Self {
        Self::fresh(
            high_scores.top_score(),
            HallOfFame::from_table(high_scores),
            language,
            SoundToggle::Enabled,
            GamepadEdgeTracker::new(),
        )
    }

    /// Starts a fresh Badger Maze session in `language`.
    #[must_use]
    pub const fn with_language(language: LanguageTag) -> Self {
        Self::with_language_and_high_scores(language, HighScoreTable::empty())
    }

    /// Starts a fresh English Badger Maze session.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_language(LanguageTag::EN)
    }

    /// Active OS UI [`LanguageTag`].
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.prefs.language
    }

    /// Updates active OS UI [`LanguageTag`] live without resetting gameplay.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.prefs.language = language;
    }

    /// Current player score.
    #[must_use]
    pub const fn score(&self) -> u32 {
        self.score.score
    }

    /// Highest score achieved in this session or loaded from the Hall of Fame.
    #[must_use]
    pub const fn high_score(&self) -> u32 {
        self.score.high_score
    }

    /// Top-10 Hall-of-Fame table.
    #[must_use]
    pub const fn high_scores(&self) -> &HighScoreTable {
        &self.score.hall.table
    }

    /// Live ranking combining the saved Top-10 Hall of Fame with the current player's live score
    /// so the player can see their rank and who they have overtaken during gameplay.
    #[must_use]
    pub fn live_leaderboard(&self) -> LiveLeaderboard {
        let strings = BadgerMazeStrings::for_language(self.language());
        let committed_rank = if self.phase() == GamePhase::GameOver {
            self.score.hall.last_rank
        } else {
            None
        };
        self.score.hall.table.live_ranking(
            PlayerName::from_str_lossy(strings.player_you()),
            self.score.score,
            self.score.level,
            committed_rank,
        )
    }

    /// Replaces the Hall-of-Fame table (e.g., loaded from SD storage) and updates the best score.
    pub fn set_high_scores(&mut self, table: HighScoreTable) {
        self.score.hall.table = table;
        let top = table.top_score();
        if top > self.score.high_score {
            self.score.high_score = top;
        }
    }

    /// Active arcade name-entry picker state (meaningful during [`GamePhase::NameEntry`]).
    #[must_use]
    pub const fn name_entry(&self) -> &NameEntryState {
        &self.score.hall.entry
    }

    /// Last player name committed during name entry, remembered to pre-fill the next score.
    #[must_use]
    pub const fn last_player_name(&self) -> Option<PlayerName> {
        self.score.hall.last_name
    }

    /// Returns a session preloaded with a remembered player name for subsequent name-entry prompts.
    #[must_use]
    pub const fn with_last_player_name(self, name: Option<PlayerName>) -> Self {
        Self {
            score: Scoreboard {
                hall: self.score.hall.with_last_name(name),
                ..self.score
            },
            ..self
        }
    }

    /// Zero-based rank (`0..5`) of the entry most recently committed on game over, if any.
    #[must_use]
    pub const fn last_high_score_rank(&self) -> Option<usize> {
        self.score.hall.last_rank
    }

    /// Consumes a pending high-score persistence snapshot after a new Hall-of-Fame entry was
    /// committed, returning `Some(table)` once so the host can flush it to SD storage.
    pub fn take_dirty_high_scores(&mut self) -> Option<HighScoreTable> {
        if self.score.hall.dirty {
            self.score.hall.dirty = false;
            Some(self.score.hall.table)
        } else {
            None
        }
    }

    /// Current level (`1..`).
    #[must_use]
    pub const fn level(&self) -> u16 {
        self.score.level
    }

    /// Remaining lives (`0..=MAX_LIVES`).
    #[must_use]
    pub const fn lives(&self) -> u8 {
        self.score.lives
    }

    /// Current [`GamePhase`].
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.world.phase
    }

    /// Current Badger Maze center position in surface pixels.
    #[must_use]
    pub const fn player_pos(&self) -> SubPos {
        self.world.player.pos
    }

    /// Current Badger Maze travel direction.
    #[must_use]
    pub const fn player_dir(&self) -> Direction {
        self.world.player.dir
    }

    /// All four ghost actors (`Blinky`, `Pinky`, `Inky`, `Clyde`).
    #[must_use]
    pub const fn ghosts(&self) -> &[Ghost; 4] {
        &self.world.ghosts
    }

    /// Remaining pellets bitfield.
    #[must_use]
    pub const fn pellets(&self) -> &PelletField {
        &self.world.pellets
    }

    /// Remaining frightened ticks (`> 0` means power mode is active).
    #[must_use]
    pub const fn frightened_ticks(&self) -> u16 {
        self.world.director.frightened_ticks()
    }

    /// Active bonus fruit, if currently spawned.
    #[must_use]
    pub const fn fruit(&self) -> Option<BonusFruit> {
        self.world.director.fruit
    }

    /// Monotonic animation tick counter.
    #[must_use]
    pub const fn tick_counter(&self) -> u32 {
        self.clock.ticks
    }

    /// Current pursuit/power mode classification for UI display.
    #[must_use]
    pub const fn play_mode(&self) -> PlayMode {
        if self.world.director.power.is_some() {
            PlayMode::Power
        } else {
            match self.world.director.wave.mode() {
                WaveMode::Scatter => PlayMode::Scatter,
                WaveMode::Chase => PlayMode::Chase,
            }
        }
    }

    /// Current status banner classification for UI display.
    #[must_use]
    pub const fn status_kind(&self) -> StatusKind {
        match self.world.phase {
            GamePhase::Ready { .. } => StatusKind::Ready,
            GamePhase::Playing if self.world.director.power.is_some() => StatusKind::Power,
            GamePhase::Playing => StatusKind::Playing,
            GamePhase::Dying { .. } => StatusKind::Dying,
            GamePhase::LevelClear { .. } => StatusKind::LevelClear,
            GamePhase::NameEntry => StatusKind::NameEntry,
            GamePhase::GameOver => StatusKind::GameOver,
        }
    }

    /// Returns `true` when Badger Maze's local sound output is muted.
    #[must_use]
    pub const fn is_sound_muted(&self) -> bool {
        self.synth.toggle().is_muted()
    }

    /// Clears the monotonic clock anchor when unfocused or covered by an overlay.
    pub fn suspend_clock(&mut self) {
        self.clock.suspend();
    }

    /// Resets the game to level 1 in a single construction step, preserving high score, Hall of
    /// Fame, remembered player name, language, and mute preference.
    pub fn restart(&mut self) {
        *self = Self::fresh(
            self.score.high_score,
            self.score.hall.for_new_game(),
            self.prefs.language,
            self.synth.toggle(),
            self.prefs.pads,
        );
    }

    /// Delivers one semantic [`AppInput`]; returns `true` when the game state visibly changed.
    pub fn handle_input(&mut self, input: AppInput) -> bool {
        if self.world.phase == GamePhase::NameEntry {
            return self.handle_name_entry_input(input);
        }
        match input {
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.queue_direction(Direction::Up),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                self.queue_direction(Direction::Down)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                self.queue_direction(Direction::Left)
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                self.queue_direction(Direction::Right)
            }
            AppInput::Char('m' | 'M') | AppInput::Action(ACTION_TOGGLE_MUTE) => {
                self.synth.flip_mute();
                true
            }
            AppInput::Char('r' | 'R') | AppInput::Action(ACTION_NEW_GAME) => {
                self.restart();
                true
            }
            AppInput::Enter => match self.world.phase {
                GamePhase::Ready { .. } => {
                    self.world.phase = GamePhase::Playing;
                    self.clock.suspend();
                    self.sync_ambience();
                    true
                }
                GamePhase::GameOver => {
                    self.restart();
                    true
                }
                _ => false,
            },
            AppInput::Gamepad(state) => self.handle_gamepad(state),
            _ => false,
        }
    }

    fn handle_name_entry_input(&mut self, input: AppInput) -> bool {
        match input {
            AppInput::ArrowUp => self.score.hall.entry.step_char(1),
            AppInput::ArrowDown => self.score.hall.entry.step_char(-1),
            AppInput::ArrowLeft => self.score.hall.entry.move_cursor(-1),
            AppInput::ArrowRight => self.score.hall.entry.move_cursor(1),
            AppInput::Backspace => self.score.hall.entry.backspace(),
            AppInput::Char(ch) => self.score.hall.entry.type_char(ch),
            AppInput::Enter => self.commit_name_entry(),
            AppInput::Action(ACTION_TOGGLE_MUTE) => {
                self.synth.flip_mute();
                true
            }
            AppInput::Action(ACTION_NEW_GAME) => {
                self.restart();
                true
            }
            AppInput::Gamepad(state) => self.handle_name_entry_gamepad(state),
            _ => false,
        }
    }

    fn handle_name_entry_gamepad(&mut self, state: badger_compositor::GamepadState) -> bool {
        use badger_compositor::GamepadState;

        let (newly_pressed, newly_dirs) = self.prefs.pads.rising_edges(state);
        // 1-indexed HID buttons: B2 = Cancel, B3 = Confirm, B4 = Backspace.
        const BTN_CANCEL: u16 = 1 << 1;
        const BTN_CONFIRM: u16 = 1 << 2;
        const BTN_BACK: u16 = 1 << 3;

        if (newly_pressed & BTN_CONFIRM) != 0 {
            return self.commit_name_entry();
        }
        if (newly_pressed & BTN_CANCEL) != 0 {
            return self.cancel_name_entry();
        }
        if (newly_pressed & BTN_BACK) != 0 {
            return self.score.hall.entry.backspace();
        }
        if (newly_dirs & GamepadState::DIR_UP) != 0 {
            return self.score.hall.entry.step_char(1);
        }
        if (newly_dirs & GamepadState::DIR_DOWN) != 0 {
            return self.score.hall.entry.step_char(-1);
        }
        if (newly_dirs & GamepadState::DIR_LEFT) != 0 {
            return self.score.hall.entry.move_cursor(-1);
        }
        if (newly_dirs & GamepadState::DIR_RIGHT) != 0 {
            return self.score.hall.entry.move_cursor(1);
        }
        false
    }

    fn commit_name_entry(&mut self) -> bool {
        let _ = self.score.hall.commit(self.score.score, self.score.level);
        self.world.phase = GamePhase::GameOver;
        true
    }

    fn cancel_name_entry(&mut self) -> bool {
        self.score.hall.cancel();
        self.world.phase = GamePhase::GameOver;
        true
    }

    fn handle_gamepad(&mut self, state: badger_compositor::GamepadState) -> bool {
        let mut changed = false;
        if state.up() {
            changed |= self.queue_direction(Direction::Up);
        } else if state.down() {
            changed |= self.queue_direction(Direction::Down);
        } else if state.left() {
            changed |= self.queue_direction(Direction::Left);
        } else if state.right() {
            changed |= self.queue_direction(Direction::Right);
        }

        let (newly_pressed, _) = self.prefs.pads.rising_edges(state);

        // 1-indexed HID buttons: B10 = Start (Enter), B9 = Reset, B4 = Mute.
        const BTN_START: u16 = 1 << 9;
        const BTN_RESET: u16 = 1 << 8;
        const BTN_MUTE: u16 = 1 << 3;
        const BTN_ACTION: u16 = (1 << 0) | (1 << 1) | (1 << 2);

        if self.world.phase == GamePhase::GameOver
            && (newly_pressed & (BTN_START | BTN_ACTION)) != 0
        {
            self.restart();
            return true;
        }
        if (newly_pressed & BTN_START) != 0 {
            changed |= self.handle_input(AppInput::Enter);
        }
        if (newly_pressed & BTN_RESET) != 0 {
            self.restart();
            changed = true;
        }
        if (newly_pressed & BTN_MUTE) != 0 {
            self.synth.flip_mute();
            changed = true;
        }
        changed
    }

    /// Queues `dir` as Badger Maze's desired heading (and starts immediately if in [`GamePhase::Ready`]).
    pub fn queue_direction(&mut self, dir: Direction) -> bool {
        match self.world.phase {
            GamePhase::Ready { .. } => {
                self.world.player.steer_immediately(dir, MazeLayout::new());
                self.world.phase = GamePhase::Playing;
                self.sync_ambience();
                true
            }
            GamePhase::Playing => self.world.player.queue(dir),
            _ => false,
        }
    }

    const fn ui_snapshot(&self) -> UiSnapshot {
        UiSnapshot {
            score: self.score,
            remaining_pellets: self.world.pellets.remaining(),
            play_mode: self.play_mode(),
            status: self.status_kind(),
        }
    }

    /// Drives the game from monotonic OS time `now_ms`, reporting whether the tick produced no
    /// change, a [`TickEffect::MediaOnly`] maze animation frame, or a [`TickEffect::FullViewport`]
    /// UI update (score, dots, mode, or status change).
    pub fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let before = self.ui_snapshot();
        if !self.tick_at(now_ms) {
            return TickEffect::Idle;
        }
        if self.ui_snapshot() == before {
            TickEffect::MediaOnly
        } else {
            TickEffect::FullViewport
        }
    }

    /// Drives the game from monotonic OS time `now_ms`; returns `true` only when a step advanced.
    pub fn tick_at(&mut self, now_ms: u64) -> bool {
        if matches!(self.world.phase, GamePhase::NameEntry | GamePhase::GameOver) {
            self.clock.anchor(now_ms);
            return false;
        }
        let steps = self.clock.steps_due(now_ms);
        let mut changed = false;
        for _ in 0..steps {
            if self.step_tick() {
                changed = true;
            }
        }
        changed
    }

    /// Advances the simulation by exactly one deterministic 25 ms game tick.
    pub fn step_tick(&mut self) -> bool {
        match self.world.phase {
            GamePhase::NameEntry | GamePhase::GameOver => false,
            GamePhase::Ready { ticks_left } => {
                self.clock.bump();
                if ticks_left <= 1 {
                    self.world.phase = GamePhase::Playing;
                    self.sync_ambience();
                } else {
                    self.world.phase = GamePhase::Ready {
                        ticks_left: ticks_left - 1,
                    };
                }
                true
            }
            GamePhase::Dying { ticks_left } => {
                self.clock.bump();
                if ticks_left <= 1 {
                    if self.score.lives <= 1 {
                        self.score.lives = 0;
                        if self.score.hall.table.qualifies(self.score.score) {
                            self.score.hall.begin_entry();
                            self.world.phase = GamePhase::NameEntry;
                        } else {
                            self.score.hall.cancel();
                            self.world.phase = GamePhase::GameOver;
                        }
                        self.synth.set_ambience(AmbienceMode::Silent);
                    } else {
                        self.score.lives -= 1;
                        self.world.reset_actors_for_life(self.score.level);
                        self.synth.set_ambience(AmbienceMode::Silent);
                    }
                } else {
                    self.world.phase = GamePhase::Dying {
                        ticks_left: ticks_left - 1,
                    };
                }
                true
            }
            GamePhase::LevelClear { ticks_left } => {
                self.clock.bump();
                if ticks_left <= 1 {
                    self.score.level = self.score.level.saturating_add(1);
                    self.world.pellets = PelletField::initial();
                    self.world.reset_actors_for_life(self.score.level);
                    self.synth.set_ambience(AmbienceMode::Silent);
                } else {
                    self.world.phase = GamePhase::LevelClear {
                        ticks_left: ticks_left - 1,
                    };
                }
                true
            }
            GamePhase::Playing => {
                self.clock.bump();
                self.step_playing();
                self.sync_ambience();
                true
            }
        }
    }

    fn step_playing(&mut self) {
        self.step_timers();
        self.step_player();
        if self.check_ghost_collisions() {
            return;
        }
        self.step_ghosts();
        let _ = self.check_ghost_collisions();
    }

    fn step_timers(&mut self) {
        self.world.director.fruit = self.world.director.fruit.and_then(BonusFruit::tick);

        if let Some(power) = self.world.director.power {
            self.world.director.power = power.tick();
            if self.world.director.power.is_none() {
                for ghost in &mut self.world.ghosts {
                    ghost.calm();
                }
            }
            return;
        }

        if self.world.director.wave.tick() {
            for ghost in &mut self.world.ghosts {
                ghost.reverse_if_active();
            }
        }
    }

    fn step_player(&mut self) {
        if !self.world.player.advance(MazeLayout::new()) {
            return;
        }

        let tile = self.world.player.pos.tile();
        match self.world.pellets.eat(tile) {
            EatenPellet::None => {}
            EatenPellet::Dot => {
                self.award_points(10);
                self.synth.play_chomp();
                self.maybe_spawn_fruit();
            }
            EatenPellet::PowerPellet => {
                self.award_points(50);
                self.synth.play_chomp();
                self.trigger_power_mode();
                self.maybe_spawn_fruit();
            }
        }

        if let Some(fruit) = self.world.director.fruit {
            if tile == FRUIT_TILE {
                self.award_points(fruit.points);
                self.synth.trigger(SoundEffect::EatFruit);
                self.world.director.fruit = None;
            }
        }

        if self.world.pellets.is_cleared() {
            self.world.phase = GamePhase::LevelClear {
                ticks_left: LEVEL_CLEAR_TICKS,
            };
            self.synth.set_ambience(AmbienceMode::Silent);
            self.synth.trigger(SoundEffect::LevelClear);
        }
    }

    fn step_ghosts(&mut self) {
        let layout = MazeLayout::new();
        let ctx = ChaseContext::new(
            self.world.player.pos.tile(),
            self.world.player.dir,
            self.world.ghosts[0].pos().tile(),
        );
        let wave = self.world.director.wave.mode();
        let power = self.world.director.power_state();
        let tick = self.clock.ticks;
        let level = self.score.level;

        for ghost in &mut self.world.ghosts {
            let steps = ghost.mode().steps_on_tick(tick, level);
            for _ in 0..steps {
                ghost.step_once(layout, wave, power, &ctx, &mut self.world.director.rng);
            }
        }
    }

    fn check_ghost_collisions(&mut self) -> bool {
        if self.world.phase != GamePhase::Playing {
            return false;
        }
        let pac_pos = self.world.player.pos;
        for i in 0..self.world.ghosts.len() {
            let ghost = self.world.ghosts[i];
            if matches!(
                ghost.mode(),
                GhostMode::InHouse { .. } | GhostMode::Exiting | GhostMode::Eyes
            ) {
                continue;
            }
            if pac_pos.distance_sq(ghost.pos()) <= HIT_RADIUS_SQ {
                if ghost.mode() == GhostMode::Frightened {
                    self.world.ghosts[i].mark_eaten();
                    let pts = self
                        .world
                        .director
                        .power
                        .as_mut()
                        .map_or(200, PowerMode::next_ghost_points);
                    self.award_points(pts);
                    self.synth.trigger(SoundEffect::EatGhost);
                } else {
                    self.world.phase = GamePhase::Dying {
                        ticks_left: DYING_TICKS,
                    };
                    self.synth.set_ambience(AmbienceMode::Silent);
                    self.synth.trigger(SoundEffect::Death);
                    return true;
                }
            }
        }
        false
    }

    fn trigger_power_mode(&mut self) {
        self.world.director.power = Some(PowerMode::for_level(self.score.level));
        for ghost in &mut self.world.ghosts {
            ghost.frighten();
        }
    }

    fn maybe_spawn_fruit(&mut self) {
        let eaten = self.world.pellets.eaten_count();
        if eaten == 50 || eaten == 120 {
            let points = 100u32.saturating_mul(u32::from(self.score.level.min(10)));
            self.world.director.fruit = Some(BonusFruit::active(FRUIT_DURATION_TICKS, points));
        }
    }

    fn award_points(&mut self, points: u32) {
        if self.score.award(points) {
            self.synth.trigger(SoundEffect::ExtraLife);
        }
    }

    fn sync_ambience(&mut self) {
        if self.world.phase != GamePhase::Playing {
            self.synth.set_ambience(AmbienceMode::Silent);
            return;
        }
        let mode = if self
            .world
            .ghosts
            .iter()
            .any(|g| g.mode() == GhostMode::Eyes)
        {
            AmbienceMode::EyesRetreat
        } else if self.world.director.power.is_some() {
            AmbienceMode::Frightened
        } else {
            let remaining = self.world.pellets.remaining();
            let intensity = match remaining {
                0..=24 => 4,
                25..=59 => 3,
                60..=99 => 2,
                100..=139 => 1,
                _ => 0,
            };
            AmbienceMode::Siren { intensity }
        };
        self.synth.set_ambience(mode);
    }
}

impl Default for BadgerMazeSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerMazeSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if matches!(self.world.phase, GamePhase::NameEntry | GamePhase::GameOver) {
            out.fill([0, 0]);
            return;
        }
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BadgerMazeSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        Self::tick_effect(self, now_ms)
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        Self::handle_input(self, input)
    }

    fn suspend_clock(&mut self) {
        Self::suspend_clock(self);
    }

    fn handle_confirm(&mut self) -> bool {
        Self::handle_input(self, AppInput::Enter)
    }
}
