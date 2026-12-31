//! # `bomber-badger`
//!
//! Classic 2D SNES-style 4-player Bomber Badger for Badger OS (`#![no_std]`, `#![forbid(unsafe_code)]`,
//! zero-heap). Supports up to 4 simultaneous USB controllers (e.g. Hama Black Force gamepads),
//! automatically assigning connected controllers to human players and filling the remaining slots
//! with a non-suicidal zero-heap CPU AI (or Player 1 Keyboard + 3 CPU when 0 controllers are
//! attached).

#![no_std]
#![forbid(unsafe_code)]

pub mod ai;
pub mod arena;
pub mod engine;
pub mod entity;
pub mod render;
pub mod sound;
pub mod ui;

pub use arena::{
    ArenaMap, Direction, GridPos, PowerUpKind, SubPos, Tile, ARENA_COLS, ARENA_ROWS,
    SPAWN_POSITIONS, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE,
};
pub use engine::{
    BomberBadgerSession, GamePhase, ACTION_NEXT_ROUND, ACTION_RESET_MATCH, ACTION_START_PAUSE,
    ACTION_TOGGLE_MUTE, ROUND_DURATION_MS, STEP_INTERVAL_MS,
};
pub use entity::{
    Bomb, CellEffect, ControllerKind, EffectGrid, Flame, FlameKind, Player, PlayerLife,
    PlayerStats, MAX_PLAYERS,
};
pub use render::BOMBER_BADGER_SURFACE_ID;
pub use sound::{BomberBadgerSynth, SoundToggle};
pub use ui::{BomberBadgerStrings, BomberBadgerUi};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{AppInput, GamepadState, MediaSurfaceSource, TickEffect};

    use super::*;

    #[test]
    fn arena_has_classic_snes_borders_pillars_safe_spawns_and_clamped_index() {
        let map = ArenaMap::generate(0x1234_5678);
        for col in 0..ARENA_COLS as u8 {
            assert_eq!(map.tile(GridPos::new(col, 0)), Tile::BorderWall);
            assert_eq!(
                map.tile(GridPos::new(col, (ARENA_ROWS - 1) as u8)),
                Tile::BorderWall
            );
        }
        assert_eq!(map.tile(GridPos::new(2, 2)), Tile::HardPillar);
        assert_eq!(map.tile(GridPos::new(6, 4)), Tile::HardPillar);
        for spawn in SPAWN_POSITIONS {
            assert_eq!(map.tile(spawn), Tile::Floor);
            assert!(spawn.is_spawn_safe_zone());
        }
        assert_eq!(map.tile(GridPos::new(2, 1)), Tile::Floor);
        assert_eq!(map.tile(GridPos::new(1, 2)), Tile::Floor);
        assert!(map.soft_block_count() > 40);

        // Out-of-bounds GridPos clamps safely without panicking.
        assert_eq!(
            GridPos::new(255, 255).index(),
            (ARENA_ROWS - 1) * ARENA_COLS + (ARENA_COLS - 1)
        );
        assert_eq!(map.tile(GridPos::new(200, 200)), Tile::BorderWall);
    }

    #[test]
    fn assigns_connected_controllers_to_humans_and_rest_to_cpu() {
        let s0 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0000);
        assert_eq!(s0.players()[0].controller(), ControllerKind::Keyboard);
        assert_eq!(s0.players()[1].controller(), ControllerKind::Cpu);
        assert_eq!(s0.players()[2].controller(), ControllerKind::Cpu);
        assert_eq!(s0.players()[3].controller(), ControllerKind::Cpu);

        let s2 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0011);
        assert_eq!(s2.players()[0].controller(), ControllerKind::Gamepad(0));
        assert_eq!(s2.players()[1].controller(), ControllerKind::Gamepad(1));
        assert_eq!(s2.players()[2].controller(), ControllerKind::Cpu);
        assert_eq!(s2.players()[3].controller(), ControllerKind::Cpu);

        let s4 = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b1111);
        for i in 0..4 {
            assert_eq!(
                s4.players()[i].controller(),
                ControllerKind::Gamepad(i as u8)
            );
        }
    }

    #[test]
    fn gamepad_hold_moves_player_and_release_stops_immediately() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);
        let start_p1 = game.players()[0].pos();
        let start_p2 = game.players()[1].pos();

        assert_eq!(game.players()[0].stats().speed_level(), 0);
        assert_eq!(game.players()[0].stats().step_sub_units(), 4);

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0
        ))));
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT,
            0
        ))));

        for _ in 0..5 {
            game.step_once();
        }
        assert_eq!(game.players()[0].pos().x, start_p1.x + 20);
        assert_eq!(game.players()[1].pos().x, start_p2.x - 20);

        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0))));
        let stopped_x = game.players()[0].pos().x;
        game.step_once();
        game.step_once();
        assert_eq!(game.players()[0].pos().x, stopped_x);
    }

    #[test]
    fn diagonal_dpad_hold_does_not_snag_on_blocked_wall_and_skates_scale_speed() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        let start_p1 = game.players()[0].pos();

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_UP | GamepadState::DIR_RIGHT,
            0
        ))));
        game.step_once();
        assert!(
            game.players()[0].pos().x > start_p1.x,
            "diagonal Up+Right at top wall should slide Right instead of snagging"
        );

        let mut stats = PlayerStats::fresh_round(0);
        let mut prev_speed = stats.step_sub_units();
        for _ in 0..5 {
            stats.apply_powerup(PowerUpKind::SpeedUp);
            assert!(stats.step_sub_units() > prev_speed);
            prev_speed = stats.step_sub_units();
        }
        assert_eq!(stats.speed_level(), entity::MAX_SPEED_LEVEL);
    }

    #[test]
    fn diagonal_analog_drift_above_pillar_never_rewinds_player_backwards() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        // Walk Right from spawn (1, 1) into the left half of corridor tile (2, 1) (above HardPillar (2, 2)).
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0
        ))));
        for _ in 0..12 {
            game.step_once();
        }
        assert_eq!(game.players()[0].tile(), GridPos::new(2, 1));
        assert!(game.players()[0].pos().offset_x() < 0);

        // Simulate analog stick drifting slightly Down while still holding Right:
        // player must NEVER slide backwards (Left) back toward (1, 1).
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT | GamepadState::DIR_DOWN,
            0,
        )));
        let mut prev_x = game.players()[0].pos().x;
        for _ in 0..20 {
            game.step_once();
            let cur_x = game.players()[0].pos().x;
            assert!(
                cur_x >= prev_x,
                "diagonal Right+Down must not rewind player backwards (prev_x={prev_x}, cur_x={cur_x})"
            );
            prev_x = cur_x;
        }
    }

    #[test]
    fn bomb_places_on_crumble_tile_detonates_and_b9_reset_does_not_double_trigger() {
        let mut grid = EffectGrid::empty();
        let pos = GridPos::new(3, 1);
        grid.set_crumble(pos);
        assert!(grid.place_bomb(Bomb::new(0, pos, 2, 1)));
        assert!(grid.has_bomb_at(pos));

        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.phase(), GamePhase::Playing);

        let before_soft = game.map().soft_block_count();
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 2))));
        assert!(game.bomb_at(GridPos::new(1, 1)).is_some());

        for _ in 0..100 {
            game.step_once();
        }
        assert!(game.bomb_at(GridPos::new(1, 1)).is_none());
        assert!(
            game.flame_at(GridPos::new(1, 1)).is_some()
                || game.map().soft_block_count() <= before_soft
        );

        // Press B9 (bit 8) to reset match, then move D-Pad while still holding B9: must NOT
        // double-reset back to Ready after starting Playing!
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 8))));
        assert_eq!(game.phase(), GamePhase::Ready);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            1 << 8
        ))));
        assert_eq!(game.phase(), GamePhase::Playing);
    }

    #[test]
    fn cpu_players_move_autonomously_and_produce_media_only_ticks() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert!(game.handle_input(AppInput::Enter));

        let p2_start = game.players()[1].pos();
        let mut media_only_seen = false;
        for step in 1..=25u64 {
            let eff = game.tick_effect(step * STEP_INTERVAL_MS);
            if eff == TickEffect::MediaOnly {
                media_only_seen = true;
            }
        }
        assert!(media_only_seen, "expected MediaOnly fast-path redraws");
        assert_ne!(
            game.players()[1].pos(),
            p2_start,
            "CPU Player 2 should move autonomously"
        );
    }

    #[test]
    fn renders_distinct_snes_tiles_and_synthesizes_explosion_audio() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0011);
        let border_px = game.sample(BOMBER_BADGER_SURFACE_ID, 5, 5);
        let floor_px = game.sample(BOMBER_BADGER_SURFACE_ID, 2 * TILE_SIZE + 10, TILE_SIZE + 10);
        let pillar_px = game.sample(
            BOMBER_BADGER_SURFACE_ID,
            2 * TILE_SIZE + 10,
            2 * TILE_SIZE + 10,
        );
        assert_ne!(border_px, floor_px);
        assert_ne!(pillar_px, floor_px);

        assert!(game.ui_tree().is_ok());
        game.set_language(LanguageTag::EN);
        assert!(game.ui_tree().is_ok());

        assert!(game.handle_input(AppInput::Enter));
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 0))));
        let mut pcm = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));
    }

    #[test]
    fn ignores_right_analog_stick_and_start_button_in_gameplay() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        assert_eq!(game.phase(), GamePhase::Ready);

        // Right analog stick must not start the match or move the player.
        assert!(
            !game.handle_input(AppInput::Gamepad(GamepadState::with_right_stick(
                0,
                0,
                GamepadState::DIR_LEFT,
                0,
            )))
        );
        assert!(
            !game.handle_input(AppInput::Gamepad(GamepadState::with_right_stick(
                0,
                0,
                GamepadState::DIR_RIGHT,
                0,
            )))
        );
        assert_eq!(game.phase(), GamePhase::Ready);

        // Start button (B10, bit 9) must not start from Ready.
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Ready);
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0))));

        // Start match via movement, then verify Start button and right stick do nothing during Playing.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0,
        ))));
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0))));

        let pos_before = game.players()[0].pos();
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(
            !game.handle_input(AppInput::Gamepad(GamepadState::with_right_stick(
                0,
                0,
                GamepadState::DIR_LEFT,
                0,
            )))
        );
        game.step_once();
        assert_eq!(game.players()[0].pos(), pos_before);
    }
}
