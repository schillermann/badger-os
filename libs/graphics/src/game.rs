//! Hardware-blind, zero-heap cartridge contract for interactive Badger OS games (`R15`):
//! - [`ArcadeGame`]: dyn-compatible 5-method contract combining [`MediaSurfaceSource`] and
//!   [`AudioSource`] with live simulation, semantic input, clock suspension, and multi-gamepad
//!   awareness.
//! - [`FakeArcadeGame`]: minimal deterministic fake for host unit tests.
//!
//! Implemented once per game (`BadgerMazeSession`, `BomberBadgerSession`, future games) and
//! consumed polymorphically via `&dyn ArcadeGame` / `&mut dyn ArcadeGame` by both the TV
//! console (`badger-console`) and desktop (`badger-desktop`) hosts.

use badger_abi::AudioSource;

use crate::app::{AppInput, TickEffect};
use crate::surface::Color;
use crate::ui::MediaSurfaceSource;

/// Hardware-blind, zero-heap, dyn-compatible cartridge contract for Badger OS games (`R15`).
pub trait ArcadeGame: MediaSurfaceSource + AudioSource {
    /// Advances the game simulation to monotonic OS timestamp `now_ms`.
    fn tick_effect(&mut self, now_ms: u64) -> TickEffect;

    /// Delivers one semantic [`AppInput`] to the game; returns `true` when visible state changed.
    fn handle_input(&mut self, input: AppInput) -> bool;

    /// Suspends the monotonic frame clock (e.g. when paused, blurred, or opening a modal) so
    /// resuming later never causes a simulation time jump.
    fn suspend_clock(&mut self);

    /// Updates the connected USB gamepad bitmask (`bits 0..4` for pads `0..4`).
    fn set_connected_gamepads(&mut self, _mask: u8) {}

    /// Handles a console-level "Confirm" press (e.g. launcher/UART confirm). Games with custom
    /// text/name entry or menu confirm semantics may override this; defaults to `AppInput::Char(' ')`.
    fn handle_confirm(&mut self) -> bool {
        self.handle_input(AppInput::Char(' '))
    }
}

/// Minimal deterministic [`ArcadeGame`] fake for testing console and desktop hosts.
#[derive(Clone, Copy, Debug)]
pub struct FakeArcadeGame {
    color: Color,
    pcm: i16,
    tick: TickEffect,
}

impl FakeArcadeGame {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(color: Color, pcm: i16, tick: TickEffect) -> Self {
        Self { color, pcm, tick }
    }
}

impl MediaSurfaceSource for FakeArcadeGame {
    fn sample(&self, _surface_id: u32, _x: u32, _y: u32) -> Color {
        self.color
    }
}

impl AudioSource for FakeArcadeGame {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        out.fill([self.pcm, self.pcm]);
    }
}

impl ArcadeGame for FakeArcadeGame {
    fn tick_effect(&mut self, _now_ms: u64) -> TickEffect {
        self.tick
    }

    fn handle_input(&mut self, _input: AppInput) -> bool {
        true
    }

    fn suspend_clock(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arcade_game_is_dyn_compatible_for_surface_audio_and_lifecycle() {
        let mut fake =
            FakeArcadeGame::new(Color::rgb(0x11, 0x22, 0x33), 1234, TickEffect::MediaOnly);
        let game: &mut dyn ArcadeGame = &mut fake;

        assert_eq!(game.sample(1, 0, 0), Color::rgb(0x11, 0x22, 0x33));
        let mut pcm = [[0i16; 2]; 4];
        game.mix_stereo_i16(&mut pcm);
        assert_eq!(pcm, [[1234, 1234]; 4]);
        assert_eq!(game.tick_effect(100), TickEffect::MediaOnly);
        assert!(game.handle_input(AppInput::ArrowLeft));
        assert!(game.handle_confirm());
        game.suspend_clock();
        game.set_connected_gamepads(0b0101);
    }
}
