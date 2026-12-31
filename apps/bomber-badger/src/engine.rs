//! Deterministic, zero-heap 4-player SNES Bomber Badger simulation engine ([`BomberBadgerSession`]).

use badger_abi::{AudioSource, LanguageTag};
use badger_compositor::{
    AppInput, ArcadeGame, GamepadState, TickEffect, UiFault, UiTree, UiTreeSource, MAX_GAMEPADS,
};

use crate::ai::CpuBrain;
use crate::arena::{ArenaDesign, ArenaMap, Direction, GridPos, Tile};
use crate::entity::{
    Bomb, CellEffect, ControllerKind, EffectGrid, Flame, FlameKind, Player, MAX_DETONATIONS,
    MAX_PLAYERS,
};
use crate::sound::{BomberBadgerSynth, SoundToggle};
use crate::ui::BomberBadgerUi;

/// Fixed simulation step period in milliseconds (40 Hz smooth SNES pacing).
pub const STEP_INTERVAL_MS: u64 = 25;
/// Round countdown duration in milliseconds (2:00 = 120 seconds).
pub const ROUND_DURATION_MS: u32 = 120_000;
/// Grace window after `<= 1` player remains alive so simultaneous KOs count as a Draw.
const ROUND_FINISH_GRACE_MS: u16 = 600;
/// Keyboard movement hold window (ms) so tap-and-hold auto-repeat glides cleanly without key-up.
const KBD_HOLD_MS: u16 = 210;

/// Minimum selectable wins needed to win a match.
pub const MIN_TARGET_WINS: u8 = 1;
/// Maximum selectable wins needed to win a match.
pub const MAX_TARGET_WINS: u8 = 9;
/// Default wins needed to win a match.
pub const DEFAULT_TARGET_WINS: u8 = 3;
/// Duration in milliseconds for the match winner figure to slide in from the right to the center.
pub const WINNER_SLIDE_MS: u32 = 1200;

/// Tactile button action IDs emitted by [`BomberBadgerUi`].
pub const ACTION_START_PAUSE: u16 = 1;
pub const ACTION_NEXT_ROUND: u16 = 2;
pub const ACTION_RESET_MATCH: u16 = 3;
pub const ACTION_TOGGLE_MUTE: u16 = 4;
pub const ACTION_DESIGN_NEXT: u16 = 5;
pub const ACTION_WINS_DEC: u16 = 6;
pub const ACTION_WINS_INC: u16 = 7;

/// Focused option row inside the pre-match setup modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupField {
    Design,
    TargetWins,
}

impl SetupField {
    /// Toggles between [`Self::Design`] and [`Self::TargetWins`].
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Design => Self::TargetWins,
            Self::TargetWins => Self::Design,
        }
    }

    /// Zero-based modal row index (`0` or `1`).
    #[must_use]
    pub const fn row_index(self) -> u8 {
        match self {
            Self::Design => 0,
            Self::TargetWins => 1,
        }
    }
}

/// High-level match & round lifecycle phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GamePhase {
    /// Pre-match setup modal: select arena design and max wins before starting.
    Setup {
        focus: SetupField,
    },
    Playing,
    Paused,
    RoundOver {
        winner: Option<u8>,
    },
    /// Match finished: `winner` reached `target_wins` and enters from the right as a large figure.
    MatchOver {
        winner: u8,
        anim_ms: u32,
    },
}

/// Complete arena simulation state (3 cohesive fields, O(1) effect grid).
#[derive(Clone, Copy, Debug)]
struct ArenaWorld {
    map: ArenaMap,
    players: [Player; MAX_PLAYERS],
    effects: EffectGrid,
}

impl ArenaWorld {
    fn new(
        design: ArenaDesign,
        seed: u32,
        connected_gamepads: u8,
        wins: [u8; MAX_PLAYERS],
    ) -> Self {
        let mut players = [
            Player::spawned(0, ControllerKind::Cpu, wins[0]),
            Player::spawned(1, ControllerKind::Cpu, wins[1]),
            Player::spawned(2, ControllerKind::Cpu, wins[2]),
            Player::spawned(3, ControllerKind::Cpu, wins[3]),
        ];
        Self::assign_controllers(&mut players, connected_gamepads);
        Self {
            map: ArenaMap::generate_with_design(design, seed),
            players,
            effects: EffectGrid::empty(),
        }
    }

    fn assign_controllers(players: &mut [Player; MAX_PLAYERS], connected_gamepads: u8) {
        let mask = connected_gamepads & 0x0F;
        for (i, player) in players.iter_mut().enumerate() {
            let kind = if (mask & (1u8 << i)) != 0 {
                ControllerKind::Gamepad(i as u8)
            } else if mask == 0 && i == 0 {
                ControllerKind::Keyboard
            } else {
                ControllerKind::Cpu
            };
            player.assign_controller(kind);
        }
    }

    fn is_blocked_for(&self, player_id: u8, pos: GridPos) -> bool {
        !self.map.tile(pos).is_walkable() || self.effects.bomb_blocks_player(pos, player_id)
    }

    fn place_bomb(&mut self, owner: u8) -> bool {
        let player = self.players[owner as usize];
        if !player.is_alive() {
            return false;
        }
        let pos = player.tile();
        if self.effects.active_bombs_for(owner) >= player.stats().max_bombs()
            || self.effects.has_bomb_at(pos)
        {
            return false;
        }
        let mut pass_mask = 0u8;
        for (idx, p) in self.players.iter().enumerate() {
            if p.is_alive() && p.tile() == pos {
                pass_mask |= 1u8 << idx;
            }
        }
        self.effects.place_bomb(Bomb::new(
            owner,
            pos,
            player.stats().flame_range(),
            pass_mask,
        ))
    }

    /// Iteratively detonates all bombs in `queue[..initial_count]` and any bombs hit by their
    /// blast rays (zero recursion on `#![no_std]` stack). Stops a blast ray upon hitting a chained
    /// bomb so freshly revealed power-ups behind the chained bomb are never immediately burned.
    fn detonate_queue(
        &mut self,
        queue: &mut [GridPos; MAX_DETONATIONS],
        initial_count: usize,
    ) -> bool {
        let mut head = 0usize;
        let mut tail = initial_count.min(MAX_DETONATIONS);
        let mut any_exploded = false;

        while head < tail {
            let origin = queue[head];
            head += 1;
            let Some(bomb) = self.effects.take_bomb(origin) else {
                continue;
            };
            any_exploded = true;
            self.effects.set_flame(bomb.pos(), FlameKind::Center);
            self.map.burn_item(bomb.pos());

            for dir in Direction::ALL {
                let mut cur = bomb.pos();
                for step in 1..=bomb.range() {
                    let Some(next) = cur.step(dir) else {
                        break;
                    };
                    match self.map.tile(next) {
                        Tile::BorderWall | Tile::HardPillar => break,
                        Tile::SoftBlock => {
                            if self.map.destroy_soft_block(next) {
                                self.effects.set_crumble(next);
                            }
                            break;
                        }
                        Tile::Floor => {
                            if self.effects.has_bomb_at(next) {
                                if tail < MAX_DETONATIONS {
                                    queue[tail] = next;
                                    tail += 1;
                                }
                                break;
                            }
                            let is_tip = step == bomb.range();
                            let kind = match (dir, is_tip) {
                                (Direction::Up, true) => FlameKind::TipUp,
                                (Direction::Down, true) => FlameKind::TipDown,
                                (Direction::Left, true) => FlameKind::TipLeft,
                                (Direction::Right, true) => FlameKind::TipRight,
                                (Direction::Up | Direction::Down, false) => FlameKind::Vertical,
                                (Direction::Left | Direction::Right, false) => {
                                    FlameKind::Horizontal
                                }
                            };
                            self.effects.set_flame(next, kind);
                            self.map.burn_item(next);
                            cur = next;
                        }
                    }
                }
            }
        }
        any_exploded
    }

    /// Eliminates every alive player standing on an active flame tile; returns `true` if any KO occurred.
    fn eliminate_burned_players(&mut self) -> bool {
        let mut any_ko = false;
        for player in &mut self.players {
            let tile = player.tile();
            if player.is_alive() && self.effects.has_flame_at(tile) && player.eliminate() {
                any_ko = true;
            }
        }
        any_ko
    }

    /// Returns `(alive_count, last_alive_player_id)`.
    fn alive_summary(&self) -> (u8, Option<u8>) {
        let mut count = 0u8;
        let mut last = None;
        for (idx, p) in self.players.iter().enumerate() {
            if p.is_alive() {
                count += 1;
                last = Some(idx as u8);
            }
        }
        (count, last)
    }
}

/// Live human input buffer across up to 4 connected gamepads + keyboard fallback (5 fields).
#[derive(Clone, Copy, Debug)]
struct InputDeck {
    connected_gamepads: u8,
    pads: [GamepadState; MAX_GAMEPADS],
    pad_preferred_dir: [Option<Direction>; MAX_GAMEPADS],
    kbd_dir: Option<Direction>,
    kbd_hold_ms: u16,
}

impl InputDeck {
    const fn new(connected_gamepads: u8) -> Self {
        Self {
            connected_gamepads: connected_gamepads & 0x0F,
            pads: [
                GamepadState::new(0, 0, 0),
                GamepadState::new(1, 0, 0),
                GamepadState::new(2, 0, 0),
                GamepadState::new(3, 0, 0),
            ],
            pad_preferred_dir: [None; MAX_GAMEPADS],
            kbd_dir: None,
            kbd_hold_ms: 0,
        }
    }

    /// Preserves physical gamepad states across a match reset so holding `B9` never double-resets.
    const fn preserved_for_reset(self) -> Self {
        Self {
            connected_gamepads: self.connected_gamepads,
            pads: self.pads,
            pad_preferred_dir: self.pad_preferred_dir,
            kbd_dir: None,
            kbd_hold_ms: 0,
        }
    }

    fn update_pad_preference(&mut self, pad_id: usize, prev_dirs: u8, new_dirs: u8) {
        let added = new_dirs & !prev_dirs;
        if added != 0 {
            self.pad_preferred_dir[pad_id] = Self::first_dir_in_mask(added);
        } else if new_dirs == 0 {
            self.pad_preferred_dir[pad_id] = None;
        } else if let Some(pref) = self.pad_preferred_dir[pad_id] {
            if (new_dirs & Self::dir_bit(pref)) == 0 {
                self.pad_preferred_dir[pad_id] = Self::first_dir_in_mask(new_dirs);
            }
        }
    }

    const fn dir_bit(dir: Direction) -> u8 {
        match dir {
            Direction::Up => GamepadState::DIR_UP,
            Direction::Down => GamepadState::DIR_DOWN,
            Direction::Left => GamepadState::DIR_LEFT,
            Direction::Right => GamepadState::DIR_RIGHT,
        }
    }

    const fn first_dir_in_mask(mask: u8) -> Option<Direction> {
        if (mask & GamepadState::DIR_UP) != 0 {
            Some(Direction::Up)
        } else if (mask & GamepadState::DIR_DOWN) != 0 {
            Some(Direction::Down)
        } else if (mask & GamepadState::DIR_LEFT) != 0 {
            Some(Direction::Left)
        } else if (mask & GamepadState::DIR_RIGHT) != 0 {
            Some(Direction::Right)
        } else {
            None
        }
    }

    /// Resolves held D-Pad / stick directions (including diagonals!) into the best cardinal
    /// direction for `player`: prefers an unobstructed axis over a wall-blocked axis, and when
    /// both diagonal axes are open, prefers the newly pressed direction for instant turns.
    fn direction_for_pad<F>(&self, pad_id: u8, player: &Player, is_blocked: F) -> Option<Direction>
    where
        F: Fn(GridPos) -> bool,
    {
        let idx = pad_id as usize;
        let pad = self.pads.get(idx)?;
        let vert = if pad.up() && !pad.down() {
            Some(Direction::Up)
        } else if pad.down() && !pad.up() {
            Some(Direction::Down)
        } else {
            None
        };
        let horiz = if pad.left() && !pad.right() {
            Some(Direction::Left)
        } else if pad.right() && !pad.left() {
            Some(Direction::Right)
        } else {
            None
        };

        match (vert, horiz) {
            (None, None) => None,
            (Some(v), None) => Some(v),
            (None, Some(h)) => Some(h),
            (Some(v), Some(h)) => {
                let v_open = player.is_ahead_open(v, &is_blocked);
                let h_open = player.is_ahead_open(h, &is_blocked);
                match (v_open, h_open) {
                    (true, false) => Some(v),
                    (false, true) => Some(h),
                    (true, true) => match self.pad_preferred_dir[idx] {
                        Some(pref) if pref == v || pref == h => Some(pref),
                        _ => Some(h),
                    },
                    (false, false) => {
                        let v_slide = player.corner_slide_sign(v, &is_blocked);
                        let h_slide = player.corner_slide_sign(h, &is_blocked);
                        let h_dx = i32::from(h.delta().0);
                        let v_dy = i32::from(v.delta().1);
                        let v_with_h = v_slide == h_dx;
                        let h_with_v = h_slide == v_dy;
                        match (v_with_h, h_with_v) {
                            (true, false) => Some(v),
                            (false, true) => Some(h),
                            _ => {
                                let v_opposes_h = v_slide == -h_dx;
                                let h_opposes_v = h_slide == -v_dy;
                                match (v_opposes_h, h_opposes_v) {
                                    (false, true) => Some(v),
                                    (true, false) => Some(h),
                                    (true, true) => None,
                                    (false, false) => match self.pad_preferred_dir[idx] {
                                        Some(pref) if pref == v || pref == h => Some(pref),
                                        _ => Some(h),
                                    },
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn decay_keyboard(&mut self, dt_ms: u16) {
        if self.kbd_hold_ms <= dt_ms {
            self.kbd_hold_ms = 0;
            self.kbd_dir = None;
        } else {
            self.kbd_hold_ms -= dt_ms;
        }
    }
}

/// Monotonic tick clock, round timer, grace timer, and phase (5 cohesive fields).
#[derive(Clone, Copy, Debug)]
struct MatchClock {
    ticks: u32,
    last_ms: Option<u64>,
    round_ms_left: u32,
    finish_grace_ms: Option<u16>,
    phase: GamePhase,
}

impl MatchClock {
    const fn setup() -> Self {
        Self {
            ticks: 0,
            last_ms: None,
            round_ms_left: ROUND_DURATION_MS,
            finish_grace_ms: None,
            phase: GamePhase::Setup {
                focus: SetupField::Design,
            },
        }
    }

    const fn playing() -> Self {
        Self {
            ticks: 0,
            last_ms: None,
            round_ms_left: ROUND_DURATION_MS,
            finish_grace_ms: None,
            phase: GamePhase::Playing,
        }
    }

    fn suspend(&mut self) {
        self.last_ms = None;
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

    /// Advances the simultaneous-KO grace timer when `<= 1` player remains alive; returns
    /// `Some(winner)` on the exact step the round transitions to [`GamePhase::RoundOver`].
    fn tick_finish_grace(
        &mut self,
        dt_ms: u16,
        alive_count: u8,
        last_alive: Option<u8>,
    ) -> Option<Option<u8>> {
        if alive_count > 1 {
            return None;
        }
        match self.finish_grace_ms {
            None => {
                self.finish_grace_ms = Some(ROUND_FINISH_GRACE_MS);
                None
            }
            Some(rem) if rem > dt_ms => {
                self.finish_grace_ms = Some(rem - dt_ms);
                None
            }
            Some(_) => {
                self.finish_grace_ms = None;
                self.phase = GamePhase::RoundOver { winner: last_alive };
                Some(last_alive)
            }
        }
    }
}

/// Immutable pre-match rules: selected [`ArenaDesign`] and win goal (2 cohesive fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MatchConfig {
    design: ArenaDesign,
    target_wins: u8,
}

impl MatchConfig {
    /// Default match configuration (Classic design, first to 3 wins).
    pub const DEFAULT: Self = Self::new(ArenaDesign::Classic, DEFAULT_TARGET_WINS);

    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(design: ArenaDesign, target_wins: u8) -> Self {
        Self {
            design,
            target_wins,
        }
    }

    /// Selected [`ArenaDesign`].
    #[must_use]
    pub const fn design(self) -> ArenaDesign {
        self.design
    }

    /// Number of round wins required to win the match (`MIN_TARGET_WINS..=MAX_TARGET_WINS`).
    #[must_use]
    pub const fn target_wins(self) -> u8 {
        self.target_wins
    }

    /// Returns a copy with `design` selected.
    #[must_use]
    pub const fn with_design(self, design: ArenaDesign) -> Self {
        Self::new(design, self.target_wins)
    }

    /// Returns a copy with `target_wins` clamped into `MIN_TARGET_WINS..=MAX_TARGET_WINS`.
    #[must_use]
    pub const fn with_target_wins(self, target_wins: u8) -> Self {
        let clamped = if target_wins < MIN_TARGET_WINS {
            MIN_TARGET_WINS
        } else if target_wins > MAX_TARGET_WINS {
            MAX_TARGET_WINS
        } else {
            target_wins
        };
        Self::new(self.design, clamped)
    }
}

/// Snapshot of sidebar UI fields so [`BomberBadgerSession::tick_effect`] can choose fast
/// [`TickEffect::MediaOnly`] partial blits whenever HUD text did not change.
///
/// The round countdown is rendered directly inside the `MediaSurface` top border bar, so active
/// play triggers zero 1-Hz full-viewport HiDPI repaints.
#[derive(Clone, Copy, PartialEq, Eq)]
struct UiSnapshot {
    phase: GamePhase,
    alive_mask: u8,
    controllers: [ControllerKind; MAX_PLAYERS],
    wins: [u8; MAX_PLAYERS],
    config: MatchConfig,
}

/// Localization, deterministic soft-block seed counter, and match setup (3 fields).
#[derive(Clone, Copy, Debug)]
struct SessionMeta {
    language: LanguageTag,
    seed_counter: u32,
    config: MatchConfig,
}

/// Complete, zero-heap 4-player Bomber Badger game session (5 cohesive fields, `Copy`, deterministic).
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerSession {
    world: ArenaWorld,
    inputs: InputDeck,
    clock: MatchClock,
    synth: BomberBadgerSynth,
    meta: SessionMeta,
}

impl BomberBadgerSession {
    /// Creates a new Bomber Badger session in `language` with `connected_gamepads` bitmask (`0..=0x0F`).
    #[must_use]
    pub fn with_language_and_gamepads(language: LanguageTag, connected_gamepads: u8) -> Self {
        let mask = connected_gamepads & 0x0F;
        let config = MatchConfig::DEFAULT;
        Self {
            world: ArenaWorld::new(config.design(), 0xB0BB_0001, mask, [0; MAX_PLAYERS]),
            inputs: InputDeck::new(mask),
            clock: MatchClock::setup(),
            synth: BomberBadgerSynth::new(SoundToggle::Enabled),
            meta: SessionMeta {
                language,
                seed_counter: 1,
                config,
            },
        }
    }

    /// Creates a new English Bomber Badger session with 0 connected gamepads (P1 Keyboard, P2-P4 CPU).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language_and_gamepads(LanguageTag::EN, 0)
    }

    /// Active OS UI [`LanguageTag`].
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.meta.language
    }

    /// Updates active OS UI [`LanguageTag`] live without resetting the round.
    pub fn set_language(&mut self, language: LanguageTag) {
        self.meta.language = language;
    }

    /// Synchronizes the bitmask of connected USB controllers (`bit i = 1` → Player `i + 1` uses
    /// `Gamepad(i)`, remaining players are CPU; if `0`, Player 1 uses `Keyboard`).
    pub fn set_connected_gamepads(&mut self, mask: u8) {
        let clamped = mask & 0x0F;
        if self.inputs.connected_gamepads != clamped {
            self.inputs.connected_gamepads = clamped;
            ArenaWorld::assign_controllers(&mut self.world.players, clamped);
        }
    }

    /// Current bitmask of connected USB controllers.
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.inputs.connected_gamepads
    }

    /// Selected [`ArenaDesign`] for the match (no progressive level-up).
    #[must_use]
    pub const fn arena_design(&self) -> ArenaDesign {
        self.meta.config.design()
    }

    /// Number of wins required to win the match (`MIN_TARGET_WINS..=MAX_TARGET_WINS`).
    #[must_use]
    pub const fn target_wins(&self) -> u8 {
        self.meta.config.target_wins()
    }

    /// Active focused row in the pre-match setup modal (`0` = level design, `1` = max wins).
    #[must_use]
    pub const fn setup_focus(&self) -> u8 {
        match self.clock.phase {
            GamePhase::Setup { focus } => focus.row_index(),
            _ => 0,
        }
    }

    /// Current [`GamePhase`].
    #[must_use]
    pub const fn phase(&self) -> GamePhase {
        self.clock.phase
    }

    /// Remaining round time in milliseconds (`0..=ROUND_DURATION_MS`).
    #[must_use]
    pub const fn round_ms_left(&self) -> u32 {
        self.clock.round_ms_left
    }

    /// Simulation animation tick counter.
    #[must_use]
    pub const fn ticks(&self) -> u32 {
        self.clock.ticks
    }

    /// Returns `true` when Bomber Badger's local sound output is muted.
    #[must_use]
    pub const fn is_sound_muted(&self) -> bool {
        self.synth.toggle().is_muted()
    }

    /// Read-only view of the 15×13 arena map.
    #[must_use]
    pub const fn map(&self) -> &ArenaMap {
        &self.world.map
    }

    /// Read-only view of all 4 players.
    #[must_use]
    pub const fn players(&self) -> &[Player; MAX_PLAYERS] {
        &self.world.players
    }

    /// Returns the O(1) per-tile [`CellEffect`] at `pos`.
    #[must_use]
    pub const fn effect_at(&self, pos: GridPos) -> CellEffect {
        self.world.effects.get(pos)
    }

    /// Returns the active bomb at `pos`, if any (O(1)).
    #[must_use]
    pub const fn bomb_at(&self, pos: GridPos) -> Option<&Bomb> {
        self.world.effects.bomb_at(pos)
    }

    /// Returns the active flame at `pos`, if any (O(1)).
    #[must_use]
    pub const fn flame_at(&self, pos: GridPos) -> Option<&Flame> {
        self.world.effects.flame_at(pos)
    }

    /// Clears the monotonic clock anchor when unfocused or covered by an overlay.
    pub fn suspend_clock(&mut self) {
        self.clock.suspend();
    }

    /// Selects `design` and refreshes the preview arena when in [`GamePhase::Setup`].
    pub fn select_arena_design(&mut self, design: ArenaDesign) {
        if !matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return;
        }
        self.meta.config = self.meta.config.with_design(design);
        self.world = ArenaWorld::new(
            design,
            0xB0BB_0001,
            self.inputs.connected_gamepads,
            [0; MAX_PLAYERS],
        );
    }

    /// Sets the number of round wins needed to win the match (clamped to `1..=9`) during [`GamePhase::Setup`].
    pub fn set_target_wins(&mut self, target_wins: u8) {
        if !matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return;
        }
        self.meta.config = self.meta.config.with_target_wins(target_wins);
    }

    /// Starts the match from [`GamePhase::Setup`] using the selected arena design and target wins.
    pub fn start_match(&mut self) {
        self.meta.seed_counter = 1;
        self.world = ArenaWorld::new(
            self.meta.config.design(),
            0xB0BB_0001,
            self.inputs.connected_gamepads,
            [0; MAX_PLAYERS],
        );
        self.clock = MatchClock::playing();
    }

    /// Starts the next round on the **same** selected arena design (no progressive level-up),
    /// preserving cumulative match wins and connected gamepads. If the match is already over,
    /// returns to the pre-match setup modal.
    pub fn start_next_round(&mut self) {
        if matches!(self.clock.phase, GamePhase::MatchOver { .. }) {
            self.reset_match();
            return;
        }
        let wins = [
            self.world.players[0].stats().wins(),
            self.world.players[1].stats().wins(),
            self.world.players[2].stats().wins(),
            self.world.players[3].stats().wins(),
        ];
        self.meta.seed_counter = self.meta.seed_counter.saturating_add(1);
        let seed = 0xB0BB_0000u32.wrapping_add(self.meta.seed_counter.wrapping_mul(0x9E37_79B9));
        self.world = ArenaWorld::new(
            self.meta.config.design(),
            seed,
            self.inputs.connected_gamepads,
            wins,
        );
        self.clock = MatchClock::playing();
    }

    /// Resets the entire match (all wins cleared) and returns to the pre-match setup modal,
    /// preserving language, mute, selected match config defaults, and live controller button states
    /// so holding `B9` never triggers a double reset.
    pub fn reset_match(&mut self) {
        let preserved_inputs = self.inputs.preserved_for_reset();
        let config = self.meta.config;
        *self = Self {
            world: ArenaWorld::new(
                config.design(),
                0xB0BB_0001,
                preserved_inputs.connected_gamepads,
                [0; MAX_PLAYERS],
            ),
            inputs: preserved_inputs,
            clock: MatchClock::setup(),
            synth: BomberBadgerSynth::new(self.synth.toggle()),
            meta: SessionMeta {
                language: self.meta.language,
                seed_counter: 1,
                config,
            },
        };
    }

    /// Publishes the ADR-001 declarative [`UiTree`] for the Bomber Badger card.
    pub fn ui_tree(&self) -> Result<UiTree, UiFault> {
        BomberBadgerUi::new(self).ui_tree()
    }

    /// Delivers one semantic [`AppInput`]; returns `true` when sidebar/HUD state changed.
    pub fn handle_input(&mut self, input: AppInput) -> bool {
        let in_setup = matches!(self.clock.phase, GamePhase::Setup { .. });
        match input {
            AppInput::Gamepad(state) => self.handle_gamepad(state),
            AppInput::ArrowUp | AppInput::Char('w' | 'W') => self.handle_kbd_move(Direction::Up),
            AppInput::ArrowDown | AppInput::Char('s' | 'S') => {
                self.handle_kbd_move(Direction::Down)
            }
            AppInput::ArrowLeft | AppInput::Char('a' | 'A') => {
                self.handle_kbd_move(Direction::Left)
            }
            AppInput::ArrowRight | AppInput::Char('d' | 'D') => {
                self.handle_kbd_move(Direction::Right)
            }
            AppInput::Char(' ') => self.try_bomb_action(0, true),
            AppInput::Enter | AppInput::Action(ACTION_START_PAUSE) => self.toggle_start_pause(),
            AppInput::Char('p' | 'P') => self.toggle_pause(),
            AppInput::Action(ACTION_NEXT_ROUND) => {
                self.start_next_round();
                true
            }
            AppInput::Char('r' | 'R') | AppInput::Action(ACTION_RESET_MATCH) => {
                self.reset_match();
                true
            }
            AppInput::Char('m' | 'M') | AppInput::Action(ACTION_TOGGLE_MUTE) => {
                self.synth.flip_mute();
                true
            }
            AppInput::Action(ACTION_DESIGN_NEXT) if in_setup => {
                self.select_arena_design(self.meta.config.design().next());
                true
            }
            AppInput::Action(ACTION_WINS_DEC) if in_setup => {
                self.set_target_wins(self.meta.config.target_wins().saturating_sub(1));
                true
            }
            AppInput::Action(ACTION_WINS_INC) if in_setup => {
                self.set_target_wins(self.meta.config.target_wins().saturating_add(1));
                true
            }
            _ => false,
        }
    }

    fn handle_setup_dir(&mut self, dir: Direction) -> bool {
        let GamePhase::Setup { focus } = self.clock.phase else {
            return false;
        };
        match dir {
            Direction::Up | Direction::Down => {
                self.clock.phase = GamePhase::Setup {
                    focus: focus.toggled(),
                };
                true
            }
            Direction::Left => match focus {
                SetupField::Design => {
                    self.select_arena_design(self.meta.config.design().prev());
                    true
                }
                SetupField::TargetWins => {
                    self.set_target_wins(self.meta.config.target_wins().saturating_sub(1));
                    true
                }
            },
            Direction::Right => match focus {
                SetupField::Design => {
                    self.select_arena_design(self.meta.config.design().next());
                    true
                }
                SetupField::TargetWins => {
                    self.set_target_wins(self.meta.config.target_wins().saturating_add(1));
                    true
                }
            },
        }
    }

    fn handle_kbd_move(&mut self, dir: Direction) -> bool {
        if matches!(self.clock.phase, GamePhase::Setup { .. }) {
            return self.handle_setup_dir(dir);
        }
        if self.clock.phase != GamePhase::Playing {
            return false;
        }
        if self.world.players[0].controller() == ControllerKind::Keyboard {
            self.inputs.kbd_dir = Some(dir);
            self.inputs.kbd_hold_ms = KBD_HOLD_MS;
        }
        false
    }

    /// Shared bomb-button phase handler for both keyboard and gamepads. Returns `true` only when
    /// a phase transition or setup selection changed the HUD (never during active play).
    fn try_bomb_action(&mut self, player_id: u8, require_keyboard: bool) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } => {
                self.start_match();
                true
            }
            GamePhase::RoundOver { .. } => {
                self.start_next_round();
                true
            }
            GamePhase::MatchOver { anim_ms, .. } => {
                if anim_ms >= WINNER_SLIDE_MS / 2 {
                    self.reset_match();
                    true
                } else {
                    false
                }
            }
            GamePhase::Playing => {
                let allowed = !require_keyboard
                    || self.world.players[player_id as usize].controller()
                        == ControllerKind::Keyboard;
                if allowed && self.world.place_bomb(player_id) {
                    self.synth.play_bomb_place();
                }
                false
            }
            GamePhase::Paused => false,
        }
    }

    fn toggle_start_pause(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Setup { .. } => {
                self.start_match();
                true
            }
            GamePhase::Paused => {
                self.clock.phase = GamePhase::Playing;
                self.clock.suspend();
                true
            }
            GamePhase::Playing => {
                self.clock.phase = GamePhase::Paused;
                self.clock.suspend();
                true
            }
            GamePhase::RoundOver { .. } => {
                self.start_next_round();
                true
            }
            GamePhase::MatchOver { .. } => {
                self.reset_match();
                true
            }
        }
    }

    fn toggle_pause(&mut self) -> bool {
        match self.clock.phase {
            GamePhase::Playing => {
                self.clock.phase = GamePhase::Paused;
                self.clock.suspend();
                true
            }
            GamePhase::Paused => {
                self.clock.phase = GamePhase::Playing;
                self.clock.suspend();
                true
            }
            _ => false,
        }
    }

    fn handle_gamepad(&mut self, state: GamepadState) -> bool {
        let pad_id = state.pad_id();
        if (pad_id as usize) >= MAX_GAMEPADS {
            return false;
        }
        let state = state.without_right_stick();

        let mut ui_changed = false;
        let pad_bit = 1u8 << pad_id;
        if (self.inputs.connected_gamepads & pad_bit) == 0 {
            self.set_connected_gamepads(self.inputs.connected_gamepads | pad_bit);
            ui_changed = true;
        }

        let prev = self.inputs.pads[pad_id as usize];
        if state.dirs() == prev.dirs() && state.buttons() == prev.buttons() {
            return ui_changed;
        }
        self.inputs.pads[pad_id as usize] = state;
        self.inputs
            .update_pad_preference(pad_id as usize, prev.dirs(), state.dirs());
        let newly_pressed = state.buttons() & !prev.buttons();
        let newly_dirs = state.dirs() & !prev.dirs();

        // Face buttons 1..=4 (bits 0..=3) drop a bomb / confirm setup; B9 (bit 8) = Reset Match;
        // L1/R1 (bits 4/5) = Mute toggle. Start (B10) and the right analog stick are inert.
        const MASK_BOMB: u16 = 0b0000_0000_0000_1111;
        const BTN_RESET: u16 = 1 << 8;
        const MASK_MUTE: u16 = (1 << 4) | (1 << 5);

        if (newly_pressed & BTN_RESET) != 0 {
            self.reset_match();
            return true;
        }
        if (newly_pressed & MASK_MUTE) != 0 {
            self.synth.flip_mute();
            ui_changed = true;
        }
        if matches!(self.clock.phase, GamePhase::Setup { .. }) {
            if let Some(dir) = InputDeck::first_dir_in_mask(newly_dirs) {
                ui_changed |= self.handle_setup_dir(dir);
            }
            if (newly_pressed & MASK_BOMB) != 0 {
                self.start_match();
                ui_changed = true;
            }
            return ui_changed;
        }
        if (newly_pressed & MASK_BOMB) != 0 {
            ui_changed |= self.try_bomb_action(pad_id, false);
        }
        ui_changed
    }

    /// Advances the simulation to `now_ms`, returning whether only the arena surface or the full
    /// card UI needs repainting.
    pub fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        let active = matches!(
            self.clock.phase,
            GamePhase::Playing | GamePhase::MatchOver { .. }
        );
        if !active {
            self.clock.suspend();
            return TickEffect::Idle;
        }
        let steps = self.clock.steps_due(now_ms);
        if steps == 0 {
            return TickEffect::Idle;
        }

        let before = self.ui_snapshot();
        for _ in 0..steps {
            if !matches!(
                self.clock.phase,
                GamePhase::Playing | GamePhase::MatchOver { .. }
            ) {
                break;
            }
            self.step_once();
        }
        let after = self.ui_snapshot();

        if before == after {
            TickEffect::MediaOnly
        } else {
            TickEffect::FullViewport
        }
    }

    /// Advances exactly one fixed 25 ms simulation step (useful for deterministic unit tests).
    pub fn step_once(&mut self) {
        let dt = STEP_INTERVAL_MS as u16;
        if let GamePhase::MatchOver { winner, anim_ms } = self.clock.phase {
            self.clock.ticks = self.clock.ticks.wrapping_add(1);
            self.clock.phase = GamePhase::MatchOver {
                winner,
                anim_ms: anim_ms.saturating_add(u32::from(dt)),
            };
            return;
        }
        if self.clock.phase != GamePhase::Playing {
            return;
        }
        self.clock.ticks = self.clock.ticks.wrapping_add(1);
        self.clock.round_ms_left = self.clock.round_ms_left.saturating_sub(u32::from(dt));
        if self.clock.round_ms_left == 0 {
            self.clock.phase = GamePhase::RoundOver { winner: None };
            return;
        }

        self.step_players(dt);
        self.inputs.decay_keyboard(dt);

        let mut detonations = [GridPos::default(); MAX_DETONATIONS];
        let expired = self
            .world
            .effects
            .tick(dt, &self.world.players, &mut detonations);
        if expired > 0 && self.world.detonate_queue(&mut detonations, expired) {
            self.synth.play_explosion();
        }

        if self.world.eliminate_burned_players() {
            self.synth.play_player_ko();
        }

        let (alive_count, last_alive) = self.world.alive_summary();
        if let Some(Some(winner_id)) = self.clock.tick_finish_grace(dt, alive_count, last_alive) {
            self.world.players[winner_id as usize].record_win();
            self.synth.play_victory();
            if self.world.players[winner_id as usize].stats().wins() >= self.meta.config.target_wins
            {
                self.clock.phase = GamePhase::MatchOver {
                    winner: winner_id,
                    anim_ms: 0,
                };
            }
        }
    }

    fn step_players(&mut self, dt_ms: u16) {
        for idx in 0..MAX_PLAYERS {
            if !self.world.players[idx].is_alive() {
                self.world.players[idx].tick_death(dt_ms);
                continue;
            }

            let (desired_dir, drop_bomb) = match self.world.players[idx].controller() {
                ControllerKind::Gamepad(pad_id) => {
                    let player = &self.world.players[idx];
                    let dir = self.inputs.direction_for_pad(pad_id, player, |pos| {
                        self.world.is_blocked_for(idx as u8, pos)
                    });
                    (dir, false)
                }
                ControllerKind::Keyboard => (self.inputs.kbd_dir, false),
                ControllerKind::Cpu => {
                    let decision = CpuBrain::new(
                        idx,
                        &self.world.map,
                        &self.world.players,
                        &self.world.effects,
                    )
                    .decide();
                    (decision.move_dir, decision.drop_bomb)
                }
            };

            if drop_bomb && self.world.place_bomb(idx as u8) {
                self.synth.play_bomb_place();
            }

            if let Some(dir) = desired_dir {
                let mut player = self.world.players[idx];
                player.move_in_direction(dir, |pos| self.world.is_blocked_for(idx as u8, pos));
                self.world.players[idx] = player;
            } else {
                self.world.players[idx].stop();
            }

            let tile = self.world.players[idx].tile();
            if let Some(item) = self.world.map.take_item(tile) {
                self.world.players[idx].collect_powerup(item);
                self.synth.play_powerup();
            }
        }
    }

    fn ui_snapshot(&self) -> UiSnapshot {
        let mut alive_mask = 0u8;
        for (idx, p) in self.world.players.iter().enumerate() {
            if p.is_alive() {
                alive_mask |= 1u8 << idx;
            }
        }
        let phase = match self.clock.phase {
            GamePhase::MatchOver { winner, .. } => GamePhase::MatchOver { winner, anim_ms: 0 },
            other => other,
        };
        UiSnapshot {
            phase,
            alive_mask,
            controllers: [
                self.world.players[0].controller(),
                self.world.players[1].controller(),
                self.world.players[2].controller(),
                self.world.players[3].controller(),
            ],
            wins: [
                self.world.players[0].stats().wins(),
                self.world.players[1].stats().wins(),
                self.world.players[2].stats().wins(),
                self.world.players[3].stats().wins(),
            ],
            config: self.meta.config,
        }
    }
}

impl Default for BomberBadgerSession {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BomberBadgerSession {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.clock.phase == GamePhase::Paused {
            out.fill([0, 0]);
            return;
        }
        self.synth.mix_stereo_i16(out);
    }
}

impl ArcadeGame for BomberBadgerSession {
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect {
        Self::tick_effect(self, now_ms)
    }

    fn handle_input(&mut self, input: AppInput) -> bool {
        Self::handle_input(self, input)
    }

    fn suspend_clock(&mut self) {
        Self::suspend_clock(self);
    }

    fn set_connected_gamepads(&mut self, mask: u8) {
        Self::set_connected_gamepads(self, mask);
    }
}
