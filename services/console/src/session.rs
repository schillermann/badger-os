//! Badger Arcade TV desktop session state machine (`Launcher` ↔ `Playing`), edge-triggered
//! gamepad & keyboard navigation, and active game hosting (`badger-maze`, `bomber-badger`).

use badger_abi::LanguageTag;
use badger_compositor::{AppInput, GamepadState, MediaSurfaceSource, TickEffect, MAX_GAMEPADS};
use badger_maze::BadgerMazeSession;
use bomber_badger::BomberBadgerSession;

use crate::catalog::{GameId, GameMetadata, GamePreviewReel};

/// Active high-level screen mode of the Badger Arcade TV desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleMode {
    /// Black-background tile launcher with cover art & 3 screenshots of the selected game.
    Launcher,
    /// Fullscreen TV gameplay for the launched [`GameId`].
    Playing(GameId),
}

/// Hardware-blind input events accepted by [`ConsoleSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsoleInput {
    /// Move selection one tile to the left (launcher) or steer left (in-game).
    Left,
    /// Move selection one tile to the right (launcher) or steer right (in-game).
    Right,
    /// Steer up (in-game).
    Up,
    /// Steer down (in-game).
    Down,
    /// Confirm / launch selected game (launcher) or primary action (in-game).
    Confirm,
    /// Return from gameplay back to the console tile launcher.
    MenuBack,
    /// Toggle the centered Controller Help modal (available in both launcher and gameplay).
    ToggleHelp,
    /// Deliver a raw semantic [`AppInput`] directly to the active game.
    App(AppInput),
    /// Digital state update from one connected USB gamepad (`pad_id` in `0..4`).
    Gamepad(GamepadState),
}

#[allow(clippy::large_enum_variant)]
enum ActiveGame {
    None,
    BadgerMaze(BadgerMazeSession),
    BomberBadger(BomberBadgerSession),
}

impl ActiveGame {
    fn surface(&self, language: LanguageTag) -> Option<(&dyn MediaSurfaceSource, GameMetadata)> {
        match self {
            Self::None => None,
            Self::BadgerMaze(session) => Some((session, GameId::BadgerMaze.metadata(language))),
            Self::BomberBadger(session) => Some((session, GameId::BomberBadger.metadata(language))),
        }
    }
}

/// Duration in milliseconds that holding `Start` or `Select` returns from gameplay to the launcher.
const EXIT_HOLD_DURATION_MS: u64 = 800;

/// Reserved USB HID gamepad button number (`1`-indexed) toggling the Controller Help modal (`L1`).
pub const HELP_GAMEPAD_BUTTON: u8 = 5;

/// Cohesive hold-to-exit timer tracking whether `Select` (B9) or `Start` (B10) has been held
/// continuously for [`EXIT_HOLD_DURATION_MS`] during gameplay.
#[derive(Clone, Copy, Debug, Default)]
struct ExitHoldTimer {
    now_ms: u64,
    held_since: Option<(u8, u64)>,
}

impl ExitHoldTimer {
    const fn new() -> Self {
        Self {
            now_ms: 0,
            held_since: None,
        }
    }

    fn reset(&mut self) {
        self.held_since = None;
    }

    fn observe(&mut self, pad: GamepadState) {
        if pad.button(9) || pad.button(10) {
            if self.held_since.is_none() {
                self.held_since = Some((pad.pad_id(), self.now_ms));
            }
        } else if matches!(self.held_since, Some((id, _)) if id == pad.pad_id()) {
            self.held_since = None;
        }
    }

    fn tick(&mut self, now_ms: u64) -> bool {
        self.now_ms = now_ms;
        matches!(
            self.held_since,
            Some((_, since_ms)) if now_ms.saturating_sub(since_ms) >= EXIT_HOLD_DURATION_MS
        )
    }
}

/// Hardware-blind Badger Arcade TV desktop controller (`#![no_std]`, zero-heap).
pub struct ConsoleSession {
    mode: ConsoleMode,
    selected_index: usize,
    language: LanguageTag,
    connected_gamepads: u8,
    prev_pads: [GamepadState; MAX_GAMEPADS],
    preview_reel: GamePreviewReel,
    active_game: ActiveGame,
    exit_hold: ExitHoldTimer,
    help_open: bool,
    dirty: bool,
}

impl ConsoleSession {
    /// Creates a fresh console session in `language`, starting on the console tile launcher
    /// with the first game selected and its 3 gameplay screenshots ready.
    #[must_use]
    pub fn with_language(language: LanguageTag) -> Self {
        let initial_game = GameId::ALL[0];
        Self {
            mode: ConsoleMode::Launcher,
            selected_index: 0,
            language,
            connected_gamepads: 0,
            prev_pads: [GamepadState::default(); MAX_GAMEPADS],
            preview_reel: GamePreviewReel::for_game(initial_game, language),
            active_game: ActiveGame::None,
            exit_hold: ExitHoldTimer::new(),
            help_open: false,
            dirty: true,
        }
    }

    /// Creates a fresh console session in German (`LanguageTag::DE`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_language(LanguageTag::DE)
    }

    /// Current console screen mode (`Launcher` or `Playing(game)`).
    #[must_use]
    pub const fn mode(&self) -> ConsoleMode {
        self.mode
    }

    /// Zero-based index of the currently selected game tile in [`GameId::ALL`].
    #[must_use]
    pub const fn selected_index(&self) -> usize {
        self.selected_index
    }

    /// Currently selected [`GameId`] in the launcher.
    #[must_use]
    pub const fn selected_game(&self) -> GameId {
        GameId::ALL[self.selected_index]
    }

    /// Metadata of the currently selected game tile in the session's active language.
    #[must_use]
    pub fn selected_metadata(&self) -> GameMetadata {
        self.selected_game().metadata(self.language)
    }

    /// Active language tag.
    #[must_use]
    pub const fn language(&self) -> LanguageTag {
        self.language
    }

    /// Bitmask of currently connected USB gamepads (`bit i` = controller `i`).
    #[must_use]
    pub const fn connected_gamepads(&self) -> u8 {
        self.connected_gamepads
    }

    /// Number of currently connected USB gamepads (`0..=4`).
    #[must_use]
    pub const fn connected_gamepad_count(&self) -> u32 {
        self.connected_gamepads.count_ones()
    }

    /// Updates the connected USB gamepad bitmask (also propagated live to Bomber Badger).
    pub fn set_connected_gamepads(&mut self, mask: u8) {
        let masked = mask & 0x0F;
        if self.connected_gamepads != masked {
            self.connected_gamepads = masked;
            if let ActiveGame::BomberBadger(ref mut session) = self.active_game {
                session.set_connected_gamepads(masked);
            }
            self.dirty = true;
        }
    }

    /// Read-only access to the 3 live-stepped gameplay screenshots for the currently selected tile.
    #[must_use]
    pub fn preview_reel(&self) -> &GamePreviewReel {
        &self.preview_reel
    }

    /// Returns the active gameplay [`MediaSurfaceSource`] and its [`GameMetadata`] while playing.
    #[must_use]
    pub fn active_game_surface(&self) -> Option<(&dyn MediaSurfaceSource, GameMetadata)> {
        self.active_game.surface(self.language)
    }

    /// Returns `true` when the display should be redrawn, and clears the dirty flag.
    pub fn take_dirty(&mut self) -> bool {
        let was_dirty = self.dirty;
        self.dirty = false;
        was_dirty
    }

    /// Returns `true` when the centered Controller Help modal is currently displayed.
    #[must_use]
    pub const fn is_help_open(&self) -> bool {
        self.help_open
    }

    /// Toggles the centered Controller Help modal (freezes gameplay ticks while open).
    pub fn toggle_help(&mut self) -> bool {
        self.help_open = !self.help_open;
        self.dirty = true;
        true
    }

    /// Returns `true` when a redraw is pending.
    #[must_use]
    pub const fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Selects a specific tile index (clamped to `GameId::ALL.len()`) and updates the 3
    /// gameplay preview screenshots immediately.
    pub fn select_index(&mut self, index: usize) -> bool {
        let count = GameId::ALL.len();
        let next = if index >= count { count - 1 } else { index };
        if next == self.selected_index {
            return false;
        }
        self.selected_index = next;
        let game = GameId::ALL[next];
        if self.preview_reel.game() != game {
            self.preview_reel = GamePreviewReel::for_game(game, self.language);
        }
        self.dirty = true;
        true
    }

    /// Launches the currently selected game fullscreen.
    pub fn launch_selected(&mut self) {
        let game = self.selected_game();
        self.active_game = match game {
            GameId::BadgerMaze => {
                ActiveGame::BadgerMaze(BadgerMazeSession::with_language(self.language))
            }
            GameId::BomberBadger => {
                ActiveGame::BomberBadger(BomberBadgerSession::with_language_and_gamepads(
                    self.language,
                    self.connected_gamepads,
                ))
            }
        };
        self.mode = ConsoleMode::Playing(game);
        self.exit_hold.reset();
        self.help_open = false;
        self.dirty = true;
    }

    /// Exits any running game and returns to the console tile launcher.
    pub fn return_to_launcher(&mut self) {
        self.exit_hold.reset();
        self.help_open = false;
        if self.mode != ConsoleMode::Launcher {
            self.active_game = ActiveGame::None;
            self.mode = ConsoleMode::Launcher;
            self.dirty = true;
        }
    }

    /// Processes one hardware-blind [`ConsoleInput`]; returns `true` when the screen needs redraw.
    pub fn handle_input(&mut self, input: ConsoleInput) -> bool {
        if matches!(input, ConsoleInput::ToggleHelp) {
            return self.toggle_help();
        }
        if self.help_open {
            return self.handle_help_modal_input(input);
        }
        match self.mode {
            ConsoleMode::Launcher => self.handle_launcher_input(input),
            ConsoleMode::Playing(_) => self.handle_playing_input(input),
        }
    }

    /// Advances the active game simulation at monotonic OS timestamp `now_ms`.
    /// Returns `true` when a new frame should be rendered to HDMI.
    pub fn tick(&mut self, now_ms: u64) -> bool {
        let hold_expired = self.exit_hold.tick(now_ms);
        if matches!(self.mode, ConsoleMode::Playing(_)) && hold_expired {
            self.return_to_launcher();
            return true;
        }
        if self.help_open {
            return false;
        }
        let changed = match self.active_game {
            ActiveGame::None => false,
            ActiveGame::BadgerMaze(ref mut session) => {
                session.tick_effect(now_ms) != TickEffect::Idle
            }
            ActiveGame::BomberBadger(ref mut session) => {
                session.tick_effect(now_ms) != TickEffect::Idle
            }
        };
        if changed {
            self.dirty = true;
        }
        changed
    }

    fn latch_pad(&mut self, pad: GamepadState) -> GamepadState {
        let slot = pad.pad_id() as usize;
        if slot < MAX_GAMEPADS {
            let prev = self.prev_pads[slot];
            self.prev_pads[slot] = pad;
            prev
        } else {
            GamepadState::default()
        }
    }

    fn handle_help_modal_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::MenuBack | ConsoleInput::App(AppInput::Escape) => {
                self.help_open = false;
                self.dirty = true;
                true
            }
            ConsoleInput::Gamepad(pad) => {
                let prev = self.latch_pad(pad);

                // Allow exiting gameplay directly via Start+Select or Home even while help is open.
                if matches!(self.mode, ConsoleMode::Playing(_))
                    && ((pad.button(9) && pad.button(10)) || pad.button(13))
                {
                    self.return_to_launcher();
                    return true;
                }

                // Reserved L1 button toggles the Help modal closed on rising edge.
                if pad.button(HELP_GAMEPAD_BUTTON) && !prev.button(HELP_GAMEPAD_BUTTON) {
                    self.help_open = false;
                    self.dirty = true;
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn handle_launcher_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::Left => {
                let count = GameId::ALL.len();
                let prev = if self.selected_index == 0 {
                    count - 1
                } else {
                    self.selected_index - 1
                };
                self.select_index(prev)
            }
            ConsoleInput::Right => {
                let next = (self.selected_index + 1) % GameId::ALL.len();
                self.select_index(next)
            }
            ConsoleInput::Confirm => {
                self.launch_selected();
                true
            }
            ConsoleInput::Gamepad(pad) => self.handle_launcher_gamepad(pad),
            ConsoleInput::App(AppInput::ArrowLeft) => {
                self.handle_launcher_input(ConsoleInput::Left)
            }
            ConsoleInput::App(AppInput::ArrowRight) => {
                self.handle_launcher_input(ConsoleInput::Right)
            }
            ConsoleInput::App(AppInput::Enter | AppInput::Char(' ')) => {
                self.launch_selected();
                true
            }
            ConsoleInput::Up
            | ConsoleInput::Down
            | ConsoleInput::MenuBack
            | ConsoleInput::ToggleHelp
            | ConsoleInput::App(_) => false,
        }
    }

    fn handle_launcher_gamepad(&mut self, pad: GamepadState) -> bool {
        if usize::from(pad.pad_id()) >= MAX_GAMEPADS {
            return false;
        }
        let prev = self.latch_pad(pad);

        if pad.button(HELP_GAMEPAD_BUTTON) && !prev.button(HELP_GAMEPAD_BUTTON) {
            return self.toggle_help();
        }

        let left_edge = pad.left() && !prev.left();
        let right_edge = pad.right() && !prev.right();
        let confirm_now = pad.button(1) || pad.button(2) || pad.button(3) || pad.button(10);
        let confirm_prev = prev.button(1) || prev.button(2) || prev.button(3) || prev.button(10);

        if left_edge {
            self.handle_launcher_input(ConsoleInput::Left)
        } else if right_edge {
            self.handle_launcher_input(ConsoleInput::Right)
        } else if confirm_now && !confirm_prev {
            self.launch_selected();
            true
        } else {
            false
        }
    }

    fn handle_playing_input(&mut self, input: ConsoleInput) -> bool {
        match input {
            ConsoleInput::MenuBack | ConsoleInput::App(AppInput::Escape) => {
                self.return_to_launcher();
                true
            }
            ConsoleInput::ToggleHelp => self.toggle_help(),
            ConsoleInput::Gamepad(pad) => {
                let prev = self.latch_pad(pad);
                // Classic console exit chord: Select (B9) + Start (B10), or Home/Guide (B13).
                if (pad.button(9) && pad.button(10)) || pad.button(13) {
                    self.return_to_launcher();
                    return true;
                }
                // Reserved L1 button opens the centered Controller Help modal from gameplay.
                if pad.button(HELP_GAMEPAD_BUTTON) && !prev.button(HELP_GAMEPAD_BUTTON) {
                    return self.toggle_help();
                }
                self.exit_hold.observe(pad);
                self.deliver_to_active_game(AppInput::Gamepad(pad))
            }
            ConsoleInput::Left => self.deliver_to_active_game(AppInput::ArrowLeft),
            ConsoleInput::Right => self.deliver_to_active_game(AppInput::ArrowRight),
            ConsoleInput::Up => self.deliver_to_active_game(AppInput::ArrowUp),
            ConsoleInput::Down => self.deliver_to_active_game(AppInput::ArrowDown),
            ConsoleInput::Confirm => self.deliver_to_active_game(AppInput::Char(' ')),
            ConsoleInput::App(app_in) => self.deliver_to_active_game(app_in),
        }
    }

    fn deliver_to_active_game(&mut self, input: AppInput) -> bool {
        let changed = match self.active_game {
            ActiveGame::None => false,
            ActiveGame::BadgerMaze(ref mut session) => session.handle_input(input),
            ActiveGame::BomberBadger(ref mut session) => session.handle_input(input),
        };
        if changed {
            self.dirty = true;
        }
        changed
    }
}

impl Default for ConsoleSession {
    fn default() -> Self {
        Self::new()
    }
}
