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

/// Hardware-blind Badger Arcade TV desktop controller (`#![no_std]`, zero-heap).
pub struct ConsoleSession {
    mode: ConsoleMode,
    selected_index: usize,
    language: LanguageTag,
    connected_gamepads: u8,
    prev_pads: [GamepadState; MAX_GAMEPADS],
    preview_reel: GamePreviewReel,
    active_game: ActiveGame,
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
        self.dirty = true;
    }

    /// Exits any running game and returns to the console tile launcher.
    pub fn return_to_launcher(&mut self) {
        if self.mode != ConsoleMode::Launcher {
            self.active_game = ActiveGame::None;
            self.mode = ConsoleMode::Launcher;
            self.dirty = true;
        }
    }

    /// Processes one hardware-blind [`ConsoleInput`]; returns `true` when the screen needs redraw.
    pub fn handle_input(&mut self, input: ConsoleInput) -> bool {
        match self.mode {
            ConsoleMode::Launcher => self.handle_launcher_input(input),
            ConsoleMode::Playing(_) => self.handle_playing_input(input),
        }
    }

    /// Advances the active game simulation at monotonic OS timestamp `now_ms`.
    /// Returns `true` when a new frame should be rendered to HDMI.
    pub fn tick(&mut self, now_ms: u64) -> bool {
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
            | ConsoleInput::App(_) => false,
        }
    }

    fn handle_launcher_gamepad(&mut self, pad: GamepadState) -> bool {
        let slot = pad.pad_id() as usize;
        if slot >= MAX_GAMEPADS {
            return false;
        }
        let prev = self.prev_pads[slot];
        self.prev_pads[slot] = pad;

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
            ConsoleInput::Gamepad(pad) => {
                let slot = pad.pad_id() as usize;
                if slot < MAX_GAMEPADS {
                    self.prev_pads[slot] = pad;
                }
                // Classic console exit chord: Select (button 9) + Start (button 10).
                if pad.button(9) && pad.button(10) {
                    self.return_to_launcher();
                    return true;
                }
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
