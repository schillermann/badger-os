//! # `badger-dig`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap subterranean gem-collecting &
//! boulder-physics action-puzzle game (**Badger Dig**) for Badger OS:
//! - 20×14 tile subterranean caves with 4 handcrafted deterministic layouts, classic Boulder Dash
//!   boulder/diamond gravity & rolling physics, horizontal boulder pushing, patrolling cave bugs,
//!   and gem-unlocked exit portals.
//! - Original 3-voice integer chiptune synthesizer (`BadgerDigSynth`) implementing
//!   [`badger_abi::AudioSource`] (`48 kHz` stereo PCM, zero-float).
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] renderer +
//!   declarative [`badger_compositor::GameHud`] sidebar & overlays (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod cave;
mod engine;
mod sound;
mod surface;

pub use cave::{
    load_cave, BadgerState, CaveBug, CaveGrid, Direction, LoadedCave, Tile, CAVE_COLS, CAVE_COUNT,
    CAVE_ROWS, MAX_BUGS, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE,
};
pub use engine::{cave_step_interval_ms, BadgerDigSession, GamePhase, STEP_INTERVAL_MS};
pub use sound::{BadgerDigSynth, SoundEffect, SoundToggle};
pub use surface::BADGER_DIG_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, GamepadState, HudOverlay, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    #[test]
    fn session_is_compact_for_stack_arrays() {
        assert!(
            core::mem::size_of::<BadgerDigSession>() < 2048,
            "BadgerDigSession must stay compact for [BadgerDigSession; 3] on stack"
        );
    }

    #[test]
    fn all_four_caves_have_valid_borders_diamonds_and_safe_spawn() {
        for cave_num in 1..=CAVE_COUNT {
            let loaded = load_cave(cave_num);
            for c in 0..CAVE_COLS {
                assert_eq!(loaded.grid.tile(c, 0), Tile::SteelWall);
                assert_eq!(loaded.grid.tile(c, CAVE_ROWS - 1), Tile::SteelWall);
            }
            for r in 0..CAVE_ROWS {
                assert_eq!(loaded.grid.tile(0, r), Tile::SteelWall);
                assert_eq!(loaded.grid.tile(CAVE_COLS - 1, r), Tile::SteelWall);
            }
            assert_eq!(loaded.grid.count_tiles(Tile::ExitClosed), 1);
            assert!(
                loaded.grid.count_tiles(Tile::Diamond) >= usize::from(loaded.gems_required),
                "cave {cave_num} must contain at least gems_required diamonds"
            );
            assert_eq!(
                loaded.grid.tile(loaded.badger.col(), loaded.badger.row()),
                Tile::Empty
            );
        }
    }

    #[test]
    fn digging_dirt_clears_tile_and_moves_badger() {
        let mut game = BadgerDigSession::new();
        let start_col = game.badger().col();
        let start_row = game.badger().row();
        assert_eq!(game.grid().tile(start_col + 1, start_row), Tile::Dirt);

        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.badger().col(), start_col + 1);
        assert_eq!(game.badger().row(), start_row);
        assert_eq!(game.grid().tile(start_col + 1, start_row), Tile::Empty);
    }

    #[test]
    fn collecting_required_gems_unlocks_exit_and_awards_score() {
        let mut game = BadgerDigSession::new();
        game.clear_test_bugs();
        game.set_test_gems_required(2);
        game.set_test_badger(2, 2, Direction::Right);
        game.set_test_tile(2, 2, Tile::Empty);
        game.set_test_tile(3, 2, Tile::Diamond);
        game.set_test_tile(4, 2, Tile::Diamond);
        game.set_test_tile(5, 2, Tile::ExitClosed);

        assert_eq!(game.gems_collected(), 0);
        assert!(game.handle_input(AppInput::Char('d')));
        assert_eq!(game.gems_collected(), 1);
        assert_eq!(game.score(), 100);
        assert_eq!(game.grid().tile(5, 2), Tile::ExitClosed);

        assert!(game.handle_input(AppInput::Char('d')));
        assert_eq!(game.gems_collected(), 2);
        assert_eq!(game.score(), 200);
        assert_eq!(game.grid().tile(5, 2), Tile::ExitOpen);
    }

    #[test]
    fn boulder_falls_through_empty_space_and_rolls_off_rounded_brick() {
        let mut game = BadgerDigSession::new();
        game.clear_test_bugs();
        game.set_test_badger(1, 1, Direction::Right);

        // Clear a small chamber around cols 5..8, rows 3..7
        for r in 3..=6 {
            for c in 5..=8 {
                game.set_test_tile(c, r, Tile::Empty);
            }
        }
        // Floor at row 7
        for c in 5..=8 {
            game.set_test_tile(c, 7, Tile::Dirt);
        }
        // Place boulder at (6, 3) above empty (6, 4) and brick at (6, 5)
        game.set_test_tile(6, 3, Tile::Boulder);
        game.set_test_tile(6, 5, Tile::BrickWall);

        // Tick 1: falls from (6, 3) to (6, 4)
        game.step_tick();
        assert_eq!(game.grid().tile(6, 3), Tile::Empty);
        assert_eq!(game.grid().tile(6, 4), Tile::Boulder);

        // Tick 2: lands on brick at (6, 5) and rolls left to (5, 4)
        game.step_tick();
        assert_eq!(game.grid().tile(6, 4), Tile::Empty);
        assert_eq!(game.grid().tile(5, 4), Tile::Boulder);

        // Tick 3: falls from (5, 4) down to (5, 5)
        game.step_tick();
        assert_eq!(game.grid().tile(5, 4), Tile::Empty);
        assert_eq!(game.grid().tile(5, 5), Tile::Boulder);
    }

    #[test]
    fn falling_boulder_crushes_cave_bug_into_bonus_diamond() {
        let mut game = BadgerDigSession::new();
        game.clear_test_bugs();
        game.set_test_badger(1, 1, Direction::Right);

        // Trap a bug at (6, 6) surrounded by dirt except empty shaft above it
        game.set_test_tile(6, 3, Tile::Boulder);
        game.set_test_tile(6, 4, Tile::Empty);
        game.set_test_tile(6, 5, Tile::Empty);
        game.set_test_tile(6, 6, Tile::Empty);
        game.set_test_tile(5, 6, Tile::Dirt);
        game.set_test_tile(7, 6, Tile::Dirt);
        game.set_test_tile(6, 7, Tile::Dirt);
        game.set_test_bug(0, Some(CaveBug::new(6, 6, Direction::Right)));

        // Tick 1: boulder falls to (6, 4), falling = true
        game.step_tick();
        assert_eq!(game.grid().tile(6, 4), Tile::Boulder);

        // Tick 2: boulder falls to (6, 5), falling = true
        game.step_tick();
        assert_eq!(game.grid().tile(6, 5), Tile::Boulder);

        // Tick 3: boulder crushes bug at (6, 6) -> becomes Diamond + 150 pts
        game.step_tick();
        assert!(game.bugs()[0].is_none(), "bug must be crushed");
        assert_eq!(game.grid().tile(6, 6), Tile::Diamond);
        assert_eq!(game.score(), 150);
    }

    #[test]
    fn horizontal_boulder_push_requires_empty_space_beyond() {
        let mut game = BadgerDigSession::new();
        game.clear_test_bugs();
        game.set_test_badger(4, 5, Direction::Right);
        game.set_test_tile(4, 5, Tile::Empty);
        game.set_test_tile(5, 5, Tile::Boulder);
        game.set_test_tile(6, 5, Tile::Empty);
        game.set_test_tile(7, 5, Tile::Dirt);

        // Push right into Empty -> succeeds
        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.badger().col(), 5);
        assert_eq!(game.grid().tile(6, 5), Tile::Boulder);

        // Try pushing again into Dirt at (7, 5) -> blocked
        assert!(!game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.badger().col(), 5);
        assert_eq!(game.grid().tile(6, 5), Tile::Boulder);
    }

    #[test]
    fn entering_open_exit_clears_cave_and_advances_to_cave_two() {
        let mut game = BadgerDigSession::new();
        game.clear_test_bugs();
        game.set_test_badger(4, 5, Direction::Right);
        game.set_test_tile(4, 5, Tile::Empty);
        game.set_test_tile(5, 5, Tile::ExitOpen);

        assert!(game.handle_input(AppInput::ArrowRight));
        assert!(matches!(game.phase(), GamePhase::CaveClear { .. }));
        assert_eq!(game.score(), 500);
        assert_eq!(game.cave(), 1);

        for _ in 0..20 {
            let _ = game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.cave(), 2);
        assert_eq!(game.gems_collected(), 0);
    }

    #[test]
    fn pause_stuck_restart_game_over_and_full_restart_work() {
        let mut game = BadgerDigSession::new();
        assert_eq!(game.lives(), 3);

        // Pause & resume via Start (button 10)
        let idle = GamepadState::default();
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Paused);
        let _ = game.handle_input(AppInput::Gamepad(idle));
        assert!(game.handle_confirm());
        assert_eq!(game.phase(), GamePhase::Playing);

        // Restart current cave costs 1 life (R / B4)
        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.lives(), 2);
        assert_eq!(game.phase(), GamePhase::Playing);

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 3))));
        assert_eq!(game.lives(), 1);
        let _ = game.handle_input(AppInput::Gamepad(idle));

        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.lives(), 0);
        assert_eq!(game.phase(), GamePhase::GameOver);

        // Confirm restarts full run
        assert!(game.handle_confirm());
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.lives(), 3);
        assert_eq!(game.cave(), 1);
        assert_eq!(game.score(), 0);
    }

    #[test]
    fn renderer_hud_audio_and_arcade_game_lifecycle_work() {
        let mut game = BadgerDigSession::with_language(LanguageTag::DE);
        game.set_connected_gamepads(0b0001);

        let hud = game.game_hud(BADGER_DIG_SURFACE_ID);
        assert!(hud.is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());

        // Check paused banner overlay
        assert!(game.handle_input(AppInput::Char('p')));
        let paused_hud = game.game_hud(BADGER_DIG_SURFACE_ID).expect("hud present");
        assert!(matches!(
            paused_hud.overlay(),
            Some(HudOverlay::Banner { .. })
        ));
        assert!(game.handle_input(AppInput::Char('p')));

        // Render surface must contain rich variety of tile colors
        let corner = game.sample(BADGER_DIG_SURFACE_ID, 0, 0);
        let mut distinct = 0u32;
        for y in (0..SURFACE_HEIGHT).step_by(8) {
            for x in (0..SURFACE_WIDTH).step_by(8) {
                if game.sample(BADGER_DIG_SURFACE_ID, x, y) != corner {
                    distinct += 1;
                }
            }
        }
        assert!(distinct > 100, "cave surface must render varied tiles");

        // Audio produces nonzero PCM until muted
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));

        assert!(game.handle_input(AppInput::Char('m')));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));

        // Monotonic clock tick & suspend_clock
        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        assert_eq!(
            game.tick_effect(1_000 + u64::from(STEP_INTERVAL_MS)),
            TickEffect::MediaOnly
        );
        game.suspend_clock();
        assert_eq!(game.tick_effect(5_000), TickEffect::Idle);
    }
}
