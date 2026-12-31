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
pub mod scene;
pub mod sound;
pub mod ui;

pub use arena::{
    warp_pad_positions, ArenaDesign, ArenaMap, ArenaSize, Direction, FloorFeature, GridPos,
    PowerUpKind, StageRules, SubPos, Tile, ARENA_COLS, ARENA_ROWS, MAX_ARENA_COLS, SPAWN_POSITIONS,
    SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE, WARP_PAD_COUNT, WARP_PAD_POSITIONS,
};
pub use engine::{
    BomberBadgerSession, GamePhase, MatchConfig, SetupField, ACTION_DESIGN_NEXT, ACTION_NEXT_ROUND,
    ACTION_RESET_MATCH, ACTION_SHOW_ITEMS, ACTION_START_PAUSE, ACTION_TOGGLE_MUTE, ACTION_WINS_DEC,
    ACTION_WINS_INC, DEFAULT_TARGET_WINS, HURRY_UP_BANNER_MS, HURRY_UP_TRIGGER_MS, MAX_TARGET_WINS,
    MIN_TARGET_WINS, ROUND_DURATION_MS, SPIRAL_CLOSE_START_MS, STEP_INTERVAL_MS, WINNER_SLIDE_MS,
};
pub use entity::{
    Bomb, CellEffect, ControllerKind, EffectGrid, Flame, FlameKind, Lawnmower, MovingBomb,
    MovingBombKind, Player, PlayerLife, PlayerStats, SkullAilment, Spotlight, MAX_PLAYERS,
};
pub use scene::{
    BOMBER_BADGER_SURFACE_ID, BOMBER_ROSTER_SURFACE_ID, ROSTER_SURFACE_HEIGHT, ROSTER_SURFACE_WIDTH,
};
pub use sound::{BomberBadgerSynth, SoundToggle};
pub use ui::{BomberBadgerStrings, BomberBadgerUi, ITEM_GUIDE_ENTRIES_DE, ITEM_GUIDE_ENTRIES_EN};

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
            (ARENA_ROWS - 1) * MAX_ARENA_COLS + (MAX_ARENA_COLS - 1)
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
        game.start_match();
        let start_p1 = game.players()[0].pos();
        let start_p2 = game.players()[1].pos();

        assert_eq!(game.players()[0].stats().speed_level(), 0);
        assert_eq!(game.players()[0].stats().step_sub_units(), 4);

        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(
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
        game.start_match();
        let start_p1 = game.players()[0].pos();

        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(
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
        game.start_match();
        // Walk Right from spawn (1, 1) into the left half of corridor tile (2, 1) (above HardPillar (2, 2)).
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(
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
        game.start_match();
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

        // Press B9 (bit 8) to return to Setup modal, then move D-Pad while still holding B9:
        // must NOT double-reset!
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 8))));
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Design
            }
        );
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            1 << 8
        ))));
        assert_eq!(game.arena_design(), ArenaDesign::WesternZone);
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Design
            }
        );
    }

    #[test]
    fn cpu_players_move_autonomously_and_produce_media_only_ticks() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        game.start_match();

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

        game.start_match();
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 0))));
        let mut pcm = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));
    }

    #[test]
    fn ignores_right_analog_stick_and_start_button_in_gameplay() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Design
            }
        );

        // Right analog stick must not change setup or start the match.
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
        assert!(matches!(game.phase(), GamePhase::Setup { .. }));
        assert_eq!(game.arena_design(), ArenaDesign::NormalZone);

        // Start button (B10, bit 9) must not start from Setup.
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert!(matches!(game.phase(), GamePhase::Setup { .. }));
        assert!(!game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0))));

        // Start match cleanly, then verify Start button and right stick do nothing during Playing.
        game.start_match();
        assert_eq!(game.phase(), GamePhase::Playing);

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

    #[test]
    fn setup_modal_selects_level_design_and_max_wins_before_starting() {
        use badger_compositor::HudOverlay;

        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Design
            }
        );
        assert_eq!(game.arena_design(), ArenaDesign::NormalZone);
        assert_eq!(game.target_wins(), DEFAULT_TARGET_WINS);
        assert_eq!(game.setup_focus(), 0);

        // Setup HUD must publish the MatchSetup modal and 4-player right-side standings
        // with STAGE + MAX. SIEGE metrics above the player list (no top HUD bar).
        let hud = game
            .game_hud(BOMBER_BADGER_SURFACE_ID)
            .expect("setup game hud");
        assert!(hud.metric(0).is_none());
        assert!(hud.lives().is_none());
        let Some(HudOverlay::MatchSetup(setup)) = hud.overlay() else {
            panic!("expected MatchSetup overlay");
        };
        assert_eq!(setup.options()[0].label(), "STAGE");
        let standings = hud.standings().expect("right-side player standings");
        assert_eq!(standings.target_wins(), DEFAULT_TARGET_WINS);
        assert_eq!(standings.rows().iter().flatten().count(), MAX_PLAYERS);
        assert_eq!(standings.metric(0).expect("stage metric").label(), "STAGE");
        assert_eq!(
            standings.metric(1).expect("max wins metric").label(),
            "MAX. SIEGE"
        );

        // Row 0: select BombZone (NormalZone -> WesternZone -> BombZone).
        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.arena_design(), ArenaDesign::WesternZone);
        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.arena_design(), ArenaDesign::BombZone);
        assert!(matches!(game.phase(), GamePhase::Setup { .. }));

        // Move to Row 1 (Max Wins) and adjust from 3 -> 5.
        assert!(game.handle_input(AppInput::ArrowDown));
        assert_eq!(game.setup_focus(), 1);
        assert!(game.handle_input(AppInput::ArrowRight));
        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.target_wins(), 5);
        assert!(matches!(game.phase(), GamePhase::Setup { .. }));

        // Single Enter press starts the match immediately with the chosen config.
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.arena_design(), ArenaDesign::BombZone);
        assert_eq!(game.target_wins(), 5);

        // Next round stays on the SAME ArenaDesign (no progressive level-up!).
        game.start_next_round();
        assert_eq!(game.arena_design(), ArenaDesign::BombZone);
        assert_eq!(game.target_wins(), 5);
    }

    #[test]
    fn all_twelve_battle_stages_have_valid_spawns_gimmicks_and_distinct_visuals() {
        assert_eq!(ArenaDesign::ALL.len(), 12);
        for design in ArenaDesign::ALL {
            let map = ArenaMap::generate_with_design(design, 0x1234_5678);
            let rules = design.rules();
            for spawn in rules.spawns() {
                assert_eq!(
                    map.tile(spawn),
                    Tile::Floor,
                    "spawn {:?} on {:?} must be walkable",
                    spawn,
                    design
                );
            }
            if design == ArenaDesign::PowerZone {
                assert_eq!(map.soft_block_count(), 0);
            } else {
                assert!(map.soft_block_count() > 25);
            }
        }

        // Stage 2 (WesternZone): players spawn inside central corral (cols 5..=9, rows 4..=8).
        let mut western = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        western.select_arena_design(ArenaDesign::WesternZone);
        for p in western.players() {
            assert!((5..=9).contains(&p.tile().col));
            assert!((4..=8).contains(&p.tile().row));
        }

        // Stage 3 (BombZone): periodically spawns SkyDrop moving bombs.
        let mut bomb_zone = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        bomb_zone.select_arena_design(ArenaDesign::BombZone);
        bomb_zone.start_match();
        let mut saw_sky_drop = false;
        for _ in 0..100 {
            bomb_zone.step_once();
            if bomb_zone
                .moving_bombs()
                .iter()
                .flatten()
                .any(|mb| matches!(mb.kind(), MovingBombKind::SkyDrop { .. }))
            {
                saw_sky_drop = true;
                break;
            }
        }
        assert!(saw_sky_drop, "BombZone must drop sky bombs onto the arena");

        // Stage 5 (BeltZone): has a conveyor loop in the center.
        let belt = ArenaMap::generate_with_design(ArenaDesign::BeltZone, 42);
        assert_eq!(
            belt.feature(GridPos::new(5, 3)),
            FloorFeature::Conveyor(Direction::Right)
        );
        assert_eq!(
            belt.feature(GridPos::new(11, 5)),
            FloorFeature::Conveyor(Direction::Down)
        );

        // Stage 6 (TunnelZone): overhead tunnels hide floor underneath.
        let tunnel = ArenaMap::generate_with_design(ArenaDesign::TunnelZone, 42);
        assert_eq!(tunnel.feature(GridPos::new(7, 3)), FloorFeature::TunnelArch);

        // Stage 7 (DuelZone): perimeter has exposed power-ups right at round start.
        let duel = ArenaMap::generate_with_design(ArenaDesign::DuelZone, 42);
        let mut exposed = 0usize;
        for col in 1..ARENA_COLS - 1 {
            if duel.item(GridPos::new(col as u8, 1)).is_some() {
                exposed += 1;
            }
        }
        assert!(exposed >= 4, "DuelZone must expose perimeter power-ups");

        // Stage 8 (FlowerZone): has 2 patrolling lawnmowers.
        let mut flower = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        flower.select_arena_design(ArenaDesign::FlowerZone);
        flower.start_match();
        let m0_before = flower.lawnmowers().expect("mowers")[0].pos();
        flower.step_once();
        assert_ne!(flower.lawnmowers().expect("mowers")[0].pos(), m0_before);

        // Stage 9 (LightZone): has 3 drifting spotlights that move over time.
        let mut light = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        light.select_arena_design(ArenaDesign::LightZone);
        light.start_match();
        let s0_before = light.spotlights().expect("spotlights")[0];
        light.step_once();
        assert_ne!(light.spotlights().expect("spotlights")[0], s0_before);

        // Stage 10 (PowerZone): starts every player with 10 bombs and 10 blast radius.
        let mut power = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        power.select_arena_design(ArenaDesign::PowerZone);
        for p in power.players() {
            assert_eq!(p.stats().max_bombs(), entity::MAX_PLAYER_BOMBS);
            assert_eq!(p.stats().flame_range(), entity::MAX_FLAME_RANGE);
        }

        // Stage 11 (WarpZone): places 5 teleporter pads.
        let warp = ArenaMap::generate_with_design(ArenaDesign::WarpZone, 42);
        for (idx, pos) in WARP_PAD_POSITIONS.iter().enumerate() {
            assert_eq!(warp.feature(*pos), FloorFeature::WarpPad(idx as u8));
        }

        // Stage 12 (SpeedZone): starts every player at maximum speed.
        let mut speed = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        speed.select_arena_design(ArenaDesign::SpeedZone);
        for p in speed.players() {
            assert_eq!(p.stats().speed_level(), entity::MAX_SPEED_LEVEL);
        }

        // Right-sidebar roster surface renders distinct player figures (tunic at dy = +2 -> y = 15).
        let game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);
        let bg = game.sample(BOMBER_ROSTER_SURFACE_ID, 150, 12);
        let p1_tunic = game.sample(BOMBER_ROSTER_SURFACE_ID, 18, 15);
        let p3_tunic = game.sample(BOMBER_ROSTER_SURFACE_ID, 18, 15 + 2 * 26);
        assert_ne!(p1_tunic, bg);
        assert_ne!(p3_tunic, bg);
        assert_ne!(p1_tunic, p3_tunic);
    }

    #[test]
    fn powerups_cap_at_ten_and_skull_ailments_affect_stats() {
        let mut stats = PlayerStats::fresh_round(0);
        for _ in 0..15 {
            stats.apply_powerup(PowerUpKind::BombUp);
            stats.apply_powerup(PowerUpKind::FireUp);
        }
        assert_eq!(stats.max_bombs(), 10);
        assert_eq!(stats.flame_range(), 10);

        let mut fresh = PlayerStats::fresh_round(0);
        fresh.apply_powerup(PowerUpKind::FullFire);
        assert_eq!(fresh.flame_range(), 10);

        fresh.apply_powerup(PowerUpKind::BombKick);
        fresh.apply_powerup(PowerUpKind::PowerGlove);
        assert!(fresh.can_kick());
        assert!(fresh.can_punch());

        // Skull Snail halves base speed; Skull TurboUncontrolled exceeds normal max speed.
        fresh.apply_powerup_with_roll(PowerUpKind::Skull, 0);
        assert_eq!(fresh.ailment_kind(), Some(SkullAilment::Snail));
        assert_eq!(fresh.step_sub_units(), 2);

        fresh.apply_powerup_with_roll(PowerUpKind::Skull, 1);
        assert_eq!(fresh.ailment_kind(), Some(SkullAilment::TurboUncontrolled));
        assert_eq!(fresh.step_sub_units(), 10);
    }

    #[test]
    fn cpu_players_move_autonomously_in_all_twelve_stages() {
        for design in ArenaDesign::ALL {
            let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
            game.select_arena_design(design);
            game.start_match();

            let start_tiles: [GridPos; MAX_PLAYERS] =
                core::array::from_fn(|i| game.players()[i].tile());
            let mut moved_tile = [false; MAX_PLAYERS];
            for _ in 0..160 {
                game.step_once();
                for idx in 1..MAX_PLAYERS {
                    if game.players()[idx].tile() != start_tiles[idx] {
                        moved_tile[idx] = true;
                    }
                }
            }
            for idx in 1..MAX_PLAYERS {
                assert!(
                    moved_tile[idx],
                    "CPU player {} never left start tile {:?} in stage {:?}",
                    idx + 1,
                    start_tiles[idx],
                    design,
                );
            }
        }
    }

    #[test]
    fn western_zone_cpus_stay_active_and_break_out_of_corral() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0);
        game.select_arena_design(ArenaDesign::WesternZone);
        game.start_match();

        for round in 0..8 {
            let initial_soft = game.map().soft_block_count();
            let mut idle_streak = [0u16; MAX_PLAYERS];
            let mut max_idle = [0u16; MAX_PLAYERS];
            let mut prev_pos: [SubPos; MAX_PLAYERS] =
                core::array::from_fn(|i| game.players()[i].pos());
            for _ in 0..2000 {
                if game.phase() != GamePhase::Playing {
                    break;
                }
                game.step_once();
                for idx in 1..MAX_PLAYERS {
                    if game.players()[idx].is_alive() {
                        if game.players()[idx].pos() == prev_pos[idx] {
                            idle_streak[idx] += 1;
                            max_idle[idx] = max_idle[idx].max(idle_streak[idx]);
                        } else {
                            idle_streak[idx] = 0;
                        }
                    }
                    prev_pos[idx] = game.players()[idx].pos();
                }
            }
            assert!(
                game.map().soft_block_count() < initial_soft || game.phase() != GamePhase::Playing,
                "WesternZone round {round}: CPUs did not blast any soft blocks!"
            );
            for (idx, &idle) in max_idle.iter().enumerate().skip(1) {
                if game.players()[idx].is_alive() {
                    assert!(
                        idle < 120,
                        "WesternZone round {round}: CPU {} froze for {} consecutive ticks at {:?}",
                        idx + 1,
                        idle,
                        game.players()[idx].tile()
                    );
                }
            }
            game.start_next_round();
        }
    }

    #[test]
    fn dynamic_arena_size_adapts_to_monitor_and_stays_locked_across_rounds() {
        assert_eq!(ArenaSize::for_monitor(640, 480), ArenaSize::new(15));
        assert_eq!(ArenaSize::for_monitor(800, 480), ArenaSize::new(17));
        assert_eq!(ArenaSize::for_monitor(1440, 900), ArenaSize::new(17));
        assert_eq!(ArenaSize::for_monitor(1280, 720), ArenaSize::new(19));
        assert_eq!(ArenaSize::for_monitor(1920, 1080), ArenaSize::new(19));
        assert_eq!(ArenaSize::for_monitor(2560, 1080), ArenaSize::new(23));

        // All 12 stages generate valid walkable spawns, 5 warp pads, and 7 spring pads on every odd width.
        for cols in [15u8, 17, 19, 21, 23] {
            let size = ArenaSize::new(cols);
            for design in ArenaDesign::ALL {
                let map = ArenaMap::generate_with_size(design, size, 0x1234_5678);
                assert_eq!(map.cols(), cols);
                for spawn in design.rules_for(size).spawns() {
                    assert_eq!(map.tile(spawn), Tile::Floor);
                }
            }
            let warp = ArenaMap::generate_with_size(ArenaDesign::WarpZone, size, 42);
            for (idx, pos) in warp_pad_positions(size).iter().enumerate() {
                assert_eq!(warp.tile(*pos), Tile::Floor);
                assert_eq!(warp.feature(*pos), FloorFeature::WarpPad(idx as u8));
            }
            let jump = ArenaMap::generate_with_size(ArenaDesign::JumpZone, size, 42);
            let center = GridPos::new(size.cols() / 2, size.rows() / 2);
            assert_eq!(jump.tile(center), Tile::Floor);
            assert_eq!(jump.feature(center), FloorFeature::SpringPad);
        }

        // Size is chosen at construction and remains structurally locked across start/next_round/reset.
        let mut game = BomberBadgerSession::with_monitor_size(LanguageTag::EN, 0, 1920, 1080);
        assert_eq!(game.arena_size().cols(), 19);
        assert_eq!(game.surface_width(), 19 * TILE_SIZE);
        game.start_match();
        assert_eq!(game.map().cols(), 19);
        game.start_next_round();
        assert_eq!(game.map().cols(), 19);
        game.reset_match();
        assert_eq!(game.map().cols(), 19);
    }

    #[test]
    fn match_winner_triggers_champion_overlay_and_media_only_animation() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0000);
        game.set_target_wins(1);
        game.start_match();

        for _ in 0..8000 {
            if matches!(game.phase(), GamePhase::MatchOver { .. }) {
                break;
            }
            if matches!(game.phase(), GamePhase::RoundOver { .. }) {
                game.start_next_round();
            }
            game.step_once();
        }
        if let GamePhase::MatchOver { winner, anim_ms } = game.phase() {
            assert_eq!(anim_ms, 0);
            assert_eq!(game.players()[usize::from(winner)].stats().wins(), 1);
            assert_eq!(game.tick_effect(100), TickEffect::MediaOnly);
            assert_eq!(game.tick_effect(125), TickEffect::MediaOnly);
            assert!(matches!(
                game.game_hud(BOMBER_BADGER_SURFACE_ID)
                    .and_then(|h| h.overlay().copied()),
                Some(badger_compositor::HudOverlay::Champion(_))
            ));
        }
    }

    #[test]
    fn top_centered_countdown_replaces_progress_bar_and_hurry_up_triggers_spiral_crush() {
        // 4 human gamepads (no CPU bombs) so we can deterministically observe the 40 s Hurry Up
        // banner, the bottom-left clockwise spiral fill, and player crush deaths!
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b1111);
        game.start_match();

        // Top border far-left (x = 30, y = 9) is normal border wall (no wide progress bar!).
        let left_border_px = game.sample(BOMBER_BADGER_SURFACE_ID, 30, 9);
        let corner_border_px = game.sample(BOMBER_BADGER_SURFACE_ID, 10, 9);
        assert_eq!(
            left_border_px, corner_border_px,
            "old wide progress bar must not be drawn on top border"
        );

        // Centered countdown clock plaque sits in the middle of the top border (x = width/2, y = 9).
        let center_x = game.surface_width() / 2;
        let clock_center_px = game.sample(BOMBER_BADGER_SURFACE_ID, center_x, 9);
        assert_ne!(
            clock_center_px, corner_border_px,
            "centered MM:SS countdown clock must render in top border center"
        );

        let bottom_left = GridPos::new(1, (ARENA_ROWS - 2) as u8);

        // Step down to 40_025 ms: Hurry Up has NOT triggered yet.
        let steps_before_hurry =
            ((ROUND_DURATION_MS - HURRY_UP_TRIGGER_MS) / (STEP_INTERVAL_MS as u32)) - 1;
        for _ in 0..steps_before_hurry {
            game.step_once();
        }
        assert_eq!(
            game.round_ms_left(),
            HURRY_UP_TRIGGER_MS + STEP_INTERVAL_MS as u32
        );
        assert!(!game.is_hurry_up_banner_active());
        assert_eq!(game.map().tile(bottom_left), Tile::Floor);

        // One more step crosses 40_000 ms -> Hurry Up banner activates immediately!
        game.step_once();
        assert_eq!(game.round_ms_left(), HURRY_UP_TRIGGER_MS);
        assert!(game.is_hurry_up_banner_active());
        assert_eq!(game.map().tile(bottom_left), Tile::Floor);

        // Center of arena renders the Hurry Up banner border/background.
        let banner_px = game.sample(
            BOMBER_BADGER_SURFACE_ID,
            game.surface_width() / 2,
            game.surface_height() / 2,
        );
        let floor_px = game.sample(BOMBER_BADGER_SURFACE_ID, 2 * TILE_SIZE + 10, TILE_SIZE + 10);
        assert_ne!(banner_px, floor_px);

        // Step through the 2-second Hurry Up banner until SPIRAL_CLOSE_START_MS (38_000 ms).
        let banner_steps = HURRY_UP_BANNER_MS / (STEP_INTERVAL_MS as u32);
        for _ in 0..banner_steps {
            game.step_once();
        }
        assert_eq!(game.round_ms_left(), SPIRAL_CLOSE_START_MS);
        assert!(!game.is_hurry_up_banner_active());

        // First spiral tile at bottom-left (1, 11) is immediately sealed, crushing P4 who spawns at (1, 11)!
        assert_eq!(game.map().tile(bottom_left), Tile::BorderWall);
        assert!(
            !game.players()[3].is_alive(),
            "P4 at bottom-left (1, 11) must die when built over by the closing spiral"
        );
        // P1 at top-left (1, 1) is still alive right after only the first tile dropped.
        assert!(game.players()[0].is_alive());

        // Keep stepping until P1 at (1, 1) is also reached and crushed by the upward left-edge spiral!
        for _ in 0..200 {
            if !game.players()[0].is_alive() {
                break;
            }
            game.step_once();
        }
        assert_eq!(game.map().tile(GridPos::new(1, 1)), Tile::BorderWall);
        assert!(
            !game.players()[0].is_alive(),
            "P1 at top-left (1, 1) must die when built over by the closing spiral"
        );

        // Continue stepping until the round concludes (all 4 corner players are crushed in order,
        // leaving the last survivor or a draw).
        for _ in 0..1600 {
            if game.phase() != GamePhase::Playing {
                break;
            }
            game.step_once();
        }
        assert!(matches!(game.phase(), GamePhase::RoundOver { .. }));
    }

    #[test]
    fn shoulder_buttons_never_mute_any_controller() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        game.start_match();
        assert!(!game.is_sound_muted());

        // Each shoulder button (L1, R1) on each of the 4 controllers must individually leave audio unmuted.
        for pad in 0..4u8 {
            for btn in [1u16 << 4, 1u16 << 5] {
                let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(pad, 0, btn)));
                assert!(
                    !game.is_sound_muted(),
                    "shoulder button {btn:#06x} on controller {} must not mute Bomber Badger",
                    pad + 1
                );
                let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(pad, 0, 0)));
            }
        }

        // Next round still produces audible PCM when a bomb is placed.
        game.start_next_round();
        assert!(!game.is_sound_muted());
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 0)));
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "expected audible bomb-place SFX in round 2"
        );
    }

    #[test]
    fn non_p1_reset_button_never_resets_active_match() {
        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        game.start_match();
        assert_eq!(game.phase(), GamePhase::Playing);

        for pad in 1..4u8 {
            let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(pad, 0, 1 << 8)));
            assert_eq!(
                game.phase(),
                GamePhase::Playing,
                "B9 on controller {} must not reset the match",
                pad + 1
            );
        }
    }

    #[test]
    fn setup_menu_items_button_lists_all_items_with_descriptions_and_returns() {
        use badger_compositor::HudOverlay;

        const B2_MASK: u16 = 1 << 1;
        const B3_MASK: u16 = 1 << 2;

        let mut game = BomberBadgerSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Design
            }
        );

        let setup_hud = game
            .game_hud(BOMBER_BADGER_SURFACE_ID)
            .expect("setup hud must be present");
        let Some(HudOverlay::MatchSetup(setup)) = setup_hud.overlay() else {
            panic!("expected MatchSetup overlay in Setup phase");
        };
        let buttons = setup.action_buttons();
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0].as_str(), "ITEMS");

        // Navigate down twice: Design (0) -> TargetWins (1) -> Items (2).
        assert!(game.handle_input(AppInput::ArrowDown));
        assert_eq!(game.setup_focus(), 1);
        assert!(game.handle_input(AppInput::ArrowDown));
        assert_eq!(game.setup_focus(), 2);
        // Left/Right on Items is a no-op; Down wraps back to Design (0), Up returns to Items (2).
        assert!(!game.handle_input(AppInput::ArrowLeft));
        assert!(!game.handle_input(AppInput::ArrowRight));
        assert!(game.handle_input(AppInput::ArrowDown));
        assert_eq!(game.setup_focus(), 0);
        assert!(game.handle_input(AppInput::ArrowUp));
        assert_eq!(game.setup_focus(), 2);

        // Press B3 on ITEMS button -> opens GamePhase::Items.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        assert_eq!(game.phase(), GamePhase::Items);
        assert!(game.ui_tree().is_ok());

        let items_hud_de = game
            .game_hud(BOMBER_BADGER_SURFACE_ID)
            .expect("items hud must be present");
        let Some(HudOverlay::InfoList(list_de)) = items_hud_de.overlay() else {
            panic!("expected InfoList overlay in Items phase");
        };
        assert_eq!(list_de.title(), "ITEMS");
        assert_eq!(list_de.entries().len(), 7);
        assert_eq!(list_de.entries()[0].name(), "BOMB UP");
        assert_eq!(list_de.entries()[1].name(), "FIRE UP");
        assert_eq!(list_de.entries()[2].name(), "FULL FIRE");
        assert_eq!(list_de.entries()[3].name(), "SPEED UP");
        assert_eq!(list_de.entries()[4].name(), "BOMB KICK");
        assert_eq!(list_de.entries()[5].name(), "POWER GLOVE");
        assert_eq!(list_de.entries()[6].name(), "TOTENKOPF");
        for entry in list_de.entries() {
            assert!(!entry.description().is_empty());
        }

        // Switching to EN updates item descriptions and skull title to English.
        game.set_language(LanguageTag::EN);
        let items_hud_en = game
            .game_hud(BOMBER_BADGER_SURFACE_ID)
            .expect("english items hud");
        let Some(HudOverlay::InfoList(list_en)) = items_hud_en.overlay() else {
            panic!("expected InfoList overlay in EN");
        };
        assert_eq!(list_en.entries().len(), 7);
        assert_eq!(list_en.entries()[6].name(), "SKULL");
        assert!(list_en.entries()[0].description().contains("bomb"));

        // Release and press B2 -> returns to Setup with focus preserved on Items.
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B2_MASK))));
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Items
            }
        );

        // Keyboard Enter on Items opens it, Escape closes it, and Desktop Action toggles it.
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.phase(), GamePhase::Items);
        assert!(game.handle_input(AppInput::Escape));
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Items
            }
        );
        assert!(game.handle_input(AppInput::Action(ACTION_SHOW_ITEMS)));
        assert_eq!(game.phase(), GamePhase::Items);
        assert!(game.handle_input(AppInput::Action(ACTION_SHOW_ITEMS)));
        assert_eq!(
            game.phase(),
            GamePhase::Setup {
                focus: SetupField::Items
            }
        );
    }
}
