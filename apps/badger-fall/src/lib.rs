//! # `badger-fall`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap falling-block arcade puzzle game
//! (**Badger Fall**) for Badger OS:
//! - Classic 10×20 well (`Playfield`) with 7 geometric 4-cell polyominoes, fair 7-bag randomizer,
//!   wall-kick rotation, lock delay, hold slot, and 2-piece preview queue.
//! - Original 3-voice integer chiptune synthesizer (`BadgerFallSynth`) implementing
//!   [`badger_abi::AudioSource`] (`48 kHz` stereo PCM, zero-float).
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] renderer +
//!   declarative [`badger_compositor::GameHud`] sidebar & overlays (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod board;
mod engine;
mod piece;
mod sound;
mod surface;

pub use board::{
    Cell, Playfield, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE, WALL_KICKS, WELL_COLS,
    WELL_ORIGIN_X, WELL_ORIGIN_Y, WELL_PIXEL_HEIGHT, WELL_PIXEL_WIDTH, WELL_ROWS,
};
pub use engine::{
    gravity_interval_ms, BadgerFallSession, GamePhase, DEFAULT_SEED, PREVIEW_QUEUE_LEN,
    STEP_INTERVAL_MS,
};
pub use piece::{
    ActivePiece, BagRandomizer, CellOffset, PieceKind, Rotation, TilePalette, PIECE_KIND_COUNT,
};
pub use sound::{BadgerFallSynth, SoundEffect, SoundToggle};
pub use surface::BADGER_FALL_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{AppInput, ArcadeGame, GamepadState, MediaSurfaceSource, TickEffect};

    use super::*;

    #[test]
    fn seven_bag_randomizer_yields_every_piece_once_per_bag() {
        let mut bag = BagRandomizer::new(DEFAULT_SEED);
        for _round in 0..4 {
            let mut seen = [false; PIECE_KIND_COUNT];
            for _ in 0..PIECE_KIND_COUNT {
                let kind = bag.next_piece();
                let idx = PieceKind::ALL
                    .iter()
                    .position(|&k| k == kind)
                    .expect("piece in ALL");
                assert!(!seen[idx], "duplicate piece {kind:?} within single 7-bag");
                seen[idx] = true;
            }
            assert!(seen.iter().all(|&s| s));
        }
    }

    #[test]
    fn every_piece_rotation_has_four_distinct_cells() {
        for kind in PieceKind::ALL {
            for rot in [Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270] {
                let cells = kind.cells(rot);
                for i in 0..4 {
                    for j in (i + 1)..4 {
                        assert_ne!(
                            cells[i], cells[j],
                            "{kind:?} at {rot:?} has overlapping cells"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn hard_drop_locks_piece_at_bottom_and_awards_distance_points() {
        let mut game = BadgerFallSession::new();
        let initial_score = game.score();
        assert!(game.handle_input(AppInput::Char(' ')));
        assert!(game.score() > initial_score, "hard drop must award points");
        assert_eq!(game.phase(), GamePhase::Playing);

        let mut filled = 0usize;
        for r in 0..WELL_ROWS {
            for c in 0..WELL_COLS {
                if game.playfield().cell_at(c, r).is_filled() {
                    filled += 1;
                }
            }
        }
        assert_eq!(filled, 4);
    }

    #[test]
    fn completing_full_row_flashes_clears_and_scores_points() {
        let mut playfield = Playfield::empty();
        for c in 0..WELL_COLS {
            playfield.set_cell(c, WELL_ROWS - 1, Cell::Filled(PieceKind::HookJ));
        }
        let mask = playfield.find_full_rows();
        assert_eq!(mask, 1u32 << (WELL_ROWS - 1));
        assert_eq!(playfield.clear_rows(mask), 1);
        assert_eq!(playfield.find_full_rows(), 0);
    }

    fn fill_row_around_landing(game: &mut BadgerFallSession) {
        let landing = game.playfield().landing_piece(game.active_piece());
        let mut bottom_row_cols = [false; WELL_COLS];
        let mut target_row = 0usize;
        for cell in landing.cells() {
            let r = cell.row() as usize;
            if r > target_row {
                target_row = r;
            }
        }
        for cell in landing.cells() {
            if cell.row() as usize == target_row {
                bottom_row_cols[cell.col() as usize] = true;
            }
        }
        for (c, &covered) in bottom_row_cols.iter().enumerate() {
            if !covered {
                game.set_test_cell(c, target_row, Cell::Filled(PieceKind::Tee));
            }
        }
    }

    #[test]
    fn line_clear_via_gameplay_transitions_through_clearing_phase_and_updates_stats() {
        let mut game = BadgerFallSession::with_seed(LanguageTag::EN, 7);
        fill_row_around_landing(&mut game);

        assert!(game.handle_input(AppInput::Char(' ')));
        assert!(
            matches!(game.phase(), GamePhase::Clearing { .. }),
            "completing a row must enter Clearing flash phase"
        );

        for _ in 0..10 {
            let _ = game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(game.lines() >= 1);
        assert!(game.score() >= 100);
        assert_eq!(game.high_score(), game.score());
    }

    #[test]
    fn hold_swap_works_once_per_piece_and_resets_after_lock() {
        let mut game = BadgerFallSession::new();
        let first = game.active_piece().kind();
        let next = game.queue()[0];

        assert!(game.handle_input(AppInput::Char('c')));
        assert_eq!(game.hold_piece(), Some(first));
        assert_eq!(game.active_piece().kind(), next);
        assert!(game.is_hold_locked());
        assert!(!game.handle_input(AppInput::Char('c')));

        assert!(game.handle_input(AppInput::Char(' ')));
        for _ in 0..10 {
            if matches!(game.phase(), GamePhase::Clearing { .. }) {
                let _ = game.step_tick();
            }
        }
        assert!(!game.is_hold_locked());
        assert!(game.handle_input(AppInput::Char('c')));
    }

    #[test]
    fn wall_kick_allows_rotating_against_left_wall() {
        let mut game = BadgerFallSession::new();
        for _ in 0..10 {
            let _ = game.handle_input(AppInput::ArrowLeft);
        }
        assert!(game.handle_input(AppInput::ArrowUp));
        assert!(game.playfield().fits(game.active_piece()));
    }

    #[test]
    fn gamepad_controls_move_rotate_pause_and_mute() {
        let mut game = BadgerFallSession::new();
        let idle = GamepadState::default();

        let start_col = game.active_piece().col();
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0
        ))));
        assert_eq!(game.active_piece().col(), start_col + 1);
        let _ = game.handle_input(AppInput::Gamepad(idle));

        let rot0 = game.active_piece().rotation();
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 2))));
        if game.active_piece().kind() != PieceKind::Square {
            assert_ne!(game.active_piece().rotation(), rot0);
        }
        let _ = game.handle_input(AppInput::Gamepad(idle));

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Paused);
        let _ = game.handle_input(AppInput::Gamepad(idle));

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Playing);
        let _ = game.handle_input(AppInput::Gamepad(idle));

        assert_eq!(game.sound_toggle(), SoundToggle::Enabled);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 5))));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
    }

    #[test]
    fn renderer_and_audio_produce_nonzero_output_and_declarative_hud() {
        let mut game = BadgerFallSession::new();
        assert!(game.game_hud(BADGER_FALL_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());

        let mut distinct = 0u32;
        let bg = game.sample(BADGER_FALL_SURFACE_ID, 0, 0);
        for y in (0..SURFACE_HEIGHT).step_by(8) {
            for x in (0..SURFACE_WIDTH).step_by(8) {
                if game.sample(BADGER_FALL_SURFACE_ID, x, y) != bg {
                    distinct += 1;
                }
            }
        }
        assert!(
            distinct > 40,
            "surface must render visible playfield & panels"
        );

        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));

        assert!(game.handle_input(AppInput::Char('m')));
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));

        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        let mut moved = false;
        for step in 1..=20 {
            if game.tick_effect(1_000 + step * 60) == TickEffect::MediaOnly {
                moved = true;
                break;
            }
        }
        assert!(moved, "gravity tick must eventually move active piece");
    }

    #[test]
    fn renderer_leaves_landing_cells_empty_below_active_piece() {
        let game = BadgerFallSession::new();
        let active = game.active_piece();
        let landing = game.playfield().landing_piece(active);
        assert_ne!(
            active.row(),
            landing.row(),
            "freshly spawned piece should be well above its landing position"
        );

        let empty_px = game.sample(
            BADGER_FALL_SURFACE_ID,
            WELL_ORIGIN_X + 1,
            WELL_ORIGIN_Y + (WELL_ROWS as u32 - 1) * TILE_SIZE + 1,
        );
        for cell in landing.cells() {
            let x = WELL_ORIGIN_X + (cell.col() as u32) * TILE_SIZE + 1;
            let y = WELL_ORIGIN_Y + (cell.row() as u32) * TILE_SIZE + 1;
            assert_eq!(
                game.sample(BADGER_FALL_SURFACE_ID, x, y),
                empty_px,
                "landing cell ({}, {}) must render as empty well",
                cell.col(),
                cell.row()
            );
        }
    }

    #[test]
    fn soft_drop_does_not_stick_after_line_clear() {
        let mut game = BadgerFallSession::with_seed(LanguageTag::EN, 7);
        fill_row_around_landing(&mut game);

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_DOWN,
            0
        ))));
        for _ in 0..80 {
            let _ = game.step_tick();
            if matches!(game.phase(), GamePhase::Clearing { .. }) {
                break;
            }
        }
        assert!(matches!(game.phase(), GamePhase::Clearing { .. }));

        // Release D-pad during the Clearing flash phase, then finish the clear.
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::default()));
        for _ in 0..10 {
            let _ = game.step_tick();
            if game.phase() == GamePhase::Playing {
                break;
            }
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.level(), 1);

        // Over 480 ms (< 760 ms level-1 gravity, >> 50 ms soft-drop interval),
        // the next piece must remain at its spawn row.
        let spawn_row = game.active_piece().row();
        for _ in 0..16 {
            let _ = game.step_tick();
        }
        assert_eq!(game.active_piece().row(), spawn_row);
    }
}
