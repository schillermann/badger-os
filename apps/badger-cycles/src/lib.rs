//! # `badger-cycles`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap 1–4 player neon Light Cycles arena
//! game (**Badger Cycles**) for Badger OS:
//! - Compact nibble-packed `64×48` arena (`1,536` bytes, `320×240` px at `5×5` px per cell) with
//!   4 neon light cycles (Cyan, Magenta, Gold, Lime), turbo boost gauge, 180° reversal protection,
//!   simultaneous head-on collision detection, and smart ray-lookahead AI bots for unconnected slots.
//! - Original 3-voice integer synthwave synthesizer (`BadgerCyclesSynth`) implementing
//!   [`badger_abi::AudioSource`] (`48 kHz` stereo PCM, zero-float).
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] surface +
//!   declarative [`badger_compositor::GameHud`] sidebar & banners (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod ai;
mod arena;
mod engine;
mod sound;
mod surface;

pub use ai::{choose_action, ray_distance, AiDecision};
pub use arena::{
    player_palette, Arena, CellState, Cycle, Direction, PlayerPalette, ARENA_COLS, ARENA_ROWS,
    CELL_SIZE, CRASH_ANIM_TICKS, MAX_BOOST, MAX_PLAYERS, PLAYER_PALETTES, SURFACE_HEIGHT,
    SURFACE_WIDTH,
};
pub use engine::{BadgerCyclesSession, GamePhase, STEP_INTERVAL_MS, TARGET_WINS};
pub use sound::{BadgerCyclesSynth, SoundEffect, SoundToggle};
pub use surface::BADGER_CYCLES_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, GamepadState, HudOverlay, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    #[test]
    fn arena_nibble_packing_stores_all_player_trails_compactly() {
        assert_eq!(core::mem::size_of::<Arena>(), 1_536);

        let mut arena = Arena::empty();
        for p in 0..MAX_PLAYERS as u8 {
            let col = usize::from(p) * 3 + 1;
            let row = usize::from(p) * 2 + 5;
            arena.set_cell(col, row, CellState::Trail(p));
            assert_eq!(arena.cell(col, row), CellState::Trail(p));
            assert!(!arena.is_free(col as i16, row as i16));
        }
        assert_eq!(arena.cell(0, 0), CellState::Empty);
        assert!(arena.is_free(0, 0));
        assert!(!arena.is_free(-1, 0));
        assert!(!arena.is_free(ARENA_COLS as i16, 0));
    }

    #[test]
    fn steering_changes_direction_and_ignores_180_degree_reversals() {
        let mut game = BadgerCyclesSession::new();
        assert_eq!(game.cycles()[0].dir(), Direction::Right);

        // 180° opposite turn (Left while moving Right) is ignored.
        assert!(!game.handle_input(AppInput::ArrowLeft));
        assert_eq!(game.cycles()[0].queued_dir(), Direction::Right);

        // 90° turn (Down) is accepted.
        assert!(game.handle_input(AppInput::ArrowDown));
        assert_eq!(game.cycles()[0].queued_dir(), Direction::Down);

        // Rapid second press to Left within the same tick before stepping is STILL ignored
        // because actual committed direction is still Right.
        assert!(!game.handle_input(AppInput::ArrowLeft));
        assert_eq!(game.cycles()[0].queued_dir(), Direction::Down);

        let start_row = game.cycles()[0].row();
        game.step_tick();
        assert_eq!(game.cycles()[0].dir(), Direction::Down);
        assert_eq!(game.cycles()[0].row(), start_row + 1);
    }

    #[test]
    fn trail_collision_eliminates_cycle_and_starts_crash_sparks() {
        let mut game = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        let p1_col = usize::from(game.cycles()[0].col());
        let p1_row = usize::from(game.cycles()[0].row());

        // Place a trail wall directly ahead of P1 (moving Right).
        game.set_test_cell(p1_col + 1, p1_row, CellState::Trail(1));
        game.step_tick();

        assert!(!game.cycles()[0].is_alive());
        assert_eq!(game.cycles()[0].crash_ticks(), CRASH_ANIM_TICKS);
        assert_eq!(game.alive_count(), 3);
    }

    #[test]
    fn ai_steers_away_from_imminent_wall_collision() {
        let mut arena = Arena::empty();
        // Place a cycle near the right wall heading Right, with a wall 1 cell ahead.
        let mut cycle = Cycle::spawn(0);
        // Move cycle to col 63, row 20 (rightmost edge) facing Right.
        cycle.advance_to((ARENA_COLS - 1) as u8, 20);
        arena.set_cell(ARENA_COLS - 1, 20, CellState::Trail(0));

        let decision = choose_action(&arena, &cycle, 1);
        assert_ne!(
            decision.dir,
            Direction::Right,
            "AI must turn away from wall"
        );
        assert_ne!(
            decision.dir,
            Direction::Left,
            "AI must never attempt a 180° reversal"
        );
    }

    #[test]
    fn turbo_boost_moves_two_cells_per_tick_and_drains_then_recharges() {
        let mut game = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        let start_col = game.cycles()[0].col();
        let start_boost = game.cycles()[0].boost();

        // Hold B1 (turbo) on gamepad 0.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 0))));
        game.step_tick();

        assert_eq!(game.cycles()[0].col(), start_col + 2);
        assert!(game.cycles()[0].boost() < start_boost);

        // Release turbo and step several ticks; boost must recharge.
        let drained = game.cycles()[0].boost();
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        game.step_tick();
        game.step_tick();
        assert!(game.cycles()[0].boost() > drained);
    }

    #[test]
    fn round_and_match_progression_crowns_champion_and_restarts() {
        let mut game = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::DE, 0b1111);
        assert_eq!(game.round(), 1);
        assert_eq!(game.wins(), [0, 0, 0, 0]);

        // Eliminate P2, P3, P4 so P1 wins Round 1.
        game.kill_test_cycle(1);
        game.kill_test_cycle(2);
        game.kill_test_cycle(3);
        game.step_tick();

        assert!(matches!(
            game.phase(),
            GamePhase::RoundOver {
                winner: Some(0),
                ..
            }
        ));
        assert_eq!(game.wins(), [1, 0, 0, 0]);

        // Confirm advances immediately to Round 2.
        assert!(game.handle_confirm());
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.round(), 2);
        assert_eq!(game.alive_count(), 4);

        // Set P1 to 2 wins and win one more round -> MatchOver with P1 as champion.
        game.set_test_wins([TARGET_WINS - 1, 0, 0, 0]);
        game.kill_test_cycle(1);
        game.kill_test_cycle(2);
        game.kill_test_cycle(3);
        game.step_tick();

        assert_eq!(game.phase(), GamePhase::MatchOver { champion: 0 });
        assert_eq!(game.wins()[0], TARGET_WINS);

        // Confirm restarts the match cleanly.
        assert!(game.handle_confirm());
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.round(), 1);
        assert_eq!(game.wins(), [0, 0, 0, 0]);
    }

    #[test]
    fn four_gamepads_steer_all_four_players_plus_pause_and_mute() {
        let mut game = BadgerCyclesSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        for i in 0..4 {
            assert!(game.is_human(i));
        }

        // Steer each player 90° off its initial heading.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_DOWN,
            0
        ))));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_UP,
            0
        ))));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            2,
            GamepadState::DIR_LEFT,
            0
        ))));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            3,
            GamepadState::DIR_RIGHT,
            0
        ))));

        assert_eq!(game.cycles()[0].queued_dir(), Direction::Down);
        assert_eq!(game.cycles()[1].queued_dir(), Direction::Up);
        assert_eq!(game.cycles()[2].queued_dir(), Direction::Left);
        assert_eq!(game.cycles()[3].queued_dir(), Direction::Right);

        // B10 (Start) pauses and unpauses.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Paused);
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Playing);

        // R1 (B6) toggles mute.
        assert_eq!(game.sound_toggle(), SoundToggle::Enabled);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 1 << 5))));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
    }

    #[test]
    fn renderer_hud_audio_and_tick_effect_produce_expected_output() {
        let mut game = BadgerCyclesSession::new();
        assert!(game.game_hud(BADGER_CYCLES_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());

        // Step a few ticks so glowing trails are drawn across the arena.
        for _ in 0..8 {
            game.step_tick();
        }

        let bg = game.sample(BADGER_CYCLES_SURFACE_ID, 3, 3);
        let mut distinct = 0u32;
        for y in (0..SURFACE_HEIGHT).step_by(5) {
            for x in (0..SURFACE_WIDTH).step_by(5) {
                if game.sample(BADGER_CYCLES_SURFACE_ID, x, y) != bg {
                    distinct += 1;
                }
            }
        }
        assert!(
            distinct > 50,
            "surface must render grid, border, and trails"
        );

        // Audio produces nonzero stereo PCM when enabled, silence when muted.
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));

        assert!(game.handle_input(AppInput::Char('m')));
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));

        // Pause exposes a declarative Banner overlay.
        assert!(game.handle_input(AppInput::Char('p')));
        let hud = game.game_hud(BADGER_CYCLES_SURFACE_ID).expect("hud");
        assert!(matches!(hud.overlay(), Some(HudOverlay::Banner { .. })));

        // Unpause and verify tick_effect drives simulation.
        assert!(game.handle_input(AppInput::Char('p')));
        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        assert_eq!(
            game.tick_effect(1_000 + u64::from(STEP_INTERVAL_MS)),
            TickEffect::MediaOnly
        );
    }

    #[test]
    fn motorcycle_sprite_and_human_player_markers_render_clearly() {
        let game_de = BadgerCyclesSession::with_language(LanguageTag::DE);
        let p1 = game_de.cycles()[0];
        let p2 = game_de.cycles()[1];
        let p1_cx = u32::from(p1.col()) * CELL_SIZE + 2;
        let p1_cy = u32::from(p1.row()) * CELL_SIZE + 2;
        let p2_cx = u32::from(p2.col()) * CELL_SIZE + 2;
        let p2_cy = u32::from(p2.row()) * CELL_SIZE + 2;

        // Motorcycle handlebars extend 4px laterally from centerline (outside the 5x5 cell).
        let bg = game_de.sample(BADGER_CYCLES_SURFACE_ID, 3, 3);
        assert_ne!(
            game_de.sample(BADGER_CYCLES_SURFACE_ID, p1_cx, p1_cy - 4),
            bg,
            "left handlebar must render outside the 5x5 cell"
        );
        assert_ne!(
            game_de.sample(BADGER_CYCLES_SURFACE_ID, p1_cx, p1_cy + 4),
            bg,
            "right handlebar must render outside the 5x5 cell"
        );
        // Rear tire extends behind the cell center along the heading (facing Right -> -x).
        assert_ne!(
            game_de.sample(BADGER_CYCLES_SURFACE_ID, p1_cx - 9, p1_cy),
            bg,
            "rear tire hub must render behind the motorcycle center"
        );

        // Human P1 has a floating "DU" badge above the motorcycle; CPU P2 does not.
        let p1_badge_px = game_de.sample(BADGER_CYCLES_SURFACE_ID, p1_cx, p1_cy - 9);
        let p2_above_px = game_de.sample(BADGER_CYCLES_SURFACE_ID, p2_cx, p2_cy - 9);
        assert_eq!(
            p1_badge_px,
            badger_compositor::Color::rgb(0xFF, 0xFF, 0xFF),
            "human player must have a pointer chevron above their motorcycle"
        );
        assert_ne!(
            p2_above_px,
            badger_compositor::Color::rgb(0xFF, 0xFF, 0xFF),
            "CPU cycles must not display a human player pointer badge"
        );

        // Sidebar highlights only the human player and labels them clearly in DE/EN.
        let hud_de = game_de.game_hud(BADGER_CYCLES_SURFACE_ID).expect("hud");
        let sidebar_de = hud_de.sidebar().expect("sidebar");
        let row0 = sidebar_de.rows()[0].expect("row 0");
        let row1 = sidebar_de.rows()[1].expect("row 1");
        assert_eq!(row0.name(), "DU (CYAN)");
        assert!(row0.is_highlighted());
        assert!(!row1.is_highlighted());

        let game_en = BadgerCyclesSession::with_language(LanguageTag::EN);
        let hud_en = game_en.game_hud(BADGER_CYCLES_SURFACE_ID).expect("hud");
        let row0_en = hud_en.sidebar().expect("sidebar").rows()[0].expect("row 0");
        assert_eq!(row0_en.name(), "YOU (CYAN)");
    }
}
