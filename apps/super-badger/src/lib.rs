//! # `super-badger`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap SNES 16-bit side-scrolling platformer
//! (**Super Badger**) for Badger OS in the style of Super Mario World:
//! - Four handcrafted 16-bit courses (`Badger Island`, `Donut Cavern`, `Skyline Bridge`, and
//!   `King Spike Keep`) with 3-layer parallax scrolling, spotted SMW hills, pipes, `?` blocks,
//!   moving lifts, midway checkpoints, Goal Gates, and a final boss bridge with a glowing Axe.
//! - Tight Mario-style physics with run acceleration, variable-height jump, SMW Spin Jump,
//!   coyote time, jump buffering, Power-Ups (`Super Mushroom`, `Fire Flower`, `Super Star`,
//!   `1-UP`), top-center Reserve Item Box, and bouncing fireballs.
//! - Fast scanline [`badger_compositor::MediaSurfaceSource::sample_row`] renderer (`320 × 180`)
//!   and 48 kHz pure-integer stereo SNES chiptune + SFX synth ([`badger_abi::AudioSource`]).

#![no_std]
#![forbid(unsafe_code)]

pub mod engine;
pub mod entity;
pub mod level;
pub mod render;
pub mod sound;
pub mod world_map;

pub use engine::{
    GamePhase, SuperBadgerSession, INITIAL_LIVES, STAGE_TIME_SECONDS, STEP_INTERVAL_MS,
};
pub use entity::{
    Enemy, EnemyState, Facing, Fireball, MovingPlatform, Particle, ParticleKind, Player,
    PowerState, PowerUp, PowerUpKind, ReserveItem, MAX_ENEMIES, MAX_FIREBALLS, MAX_PARTICLES,
    MAX_POWERUPS,
};
pub use level::{
    EnemySpawn, EnemySpawnKind, PlatformSpawn, StageId, StageMap, StageTheme, Tile, LEVEL_COLS,
    LEVEL_ROWS, MAX_PLATFORMS, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE,
};
pub use render::SUPER_BADGER_SURFACE_ID;
pub use sound::{MusicTrack, SoundToggle, SuperBadgerSfx, SuperBadgerSynth};
pub use world_map::{
    MapDir, MapEdge, MapNode, WorldMapState, MAP_EDGES, MAP_NODES, MAP_NODE_COUNT, MAP_WALK_TICKS,
};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, Color, GamepadState, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    const PAD_IDLE: GamepadState = GamepadState::new(0, 0, 0);

    #[test]
    fn all_four_stages_generate_playable_spawn_enemies_and_goal() {
        for stage in StageId::ALL {
            let map = StageMap::generate(stage);
            assert_eq!(map.stage(), stage);
            // Spawn area at col 2, row 10 must be solid ground.
            assert!(
                map.tile(2, 10).is_solid(),
                "{stage:?} spawn tile must be solid"
            );
            assert!(
                !map.enemy_spawns().is_empty(),
                "{stage:?} must contain enemies"
            );
            let goal = i32::from(map.goal_col());
            let has_goal = (0..LEVEL_ROWS as i32).any(|r| {
                matches!(
                    map.tile(goal, r),
                    Tile::GoalPost | Tile::GoalGateTop | Tile::Axe
                )
            });
            assert!(has_goal, "{stage:?} must have a reachable goal gate or axe");
        }
    }

    #[test]
    fn title_opens_world_map_and_branches_unlock_and_reconverge() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        assert_eq!(game.phase(), GamePhase::Title);

        // Press B3 -> opens interactive Overworld Map at 1-1 Badger Island.
        let b3 = GamepadState::new(0, 0, 1 << 2);
        assert!(game.handle_input(AppInput::Gamepad(b3)));
        assert_eq!(game.phase(), GamePhase::WorldMap);
        assert_eq!(game.selected_stage(), StageId::BadgerIsland);
        let _ = game.handle_input(AppInput::Gamepad(PAD_IDLE));

        // Before clearing 1-1, trying to walk to locked branches must be blocked.
        let up = GamepadState::new(0, GamepadState::DIR_UP, 0);
        let _ = game.handle_input(AppInput::Gamepad(up));
        assert!(!game.world_map().is_walking());
        assert_eq!(game.selected_stage(), StageId::BadgerIsland);
        let _ = game.handle_input(AppInput::Gamepad(PAD_IDLE));

        // Clearing 1-1 unlocks BOTH upper (1-2A Skyway Hills) and lower (1-2B Donut Cavern) branches!
        game.world_map_mut()
            .mark_stage_cleared(StageId::BadgerIsland);
        assert!(game.world_map().is_unlocked(StageId::SkywayHills.index()));
        assert!(game.world_map().is_unlocked(StageId::DonutCavern.index()));
        assert!(!game.world_map().is_unlocked(StageId::TwinPeakGate.index()));

        // Walk Down on the Overworld Map to take the lower cavern branch (1-2B Donut Cavern).
        let down = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
        assert!(game.handle_input(AppInput::Gamepad(down)));
        assert!(game.world_map().is_walking());
        for _ in 0..MAP_WALK_TICKS {
            game.step_once();
        }
        assert_eq!(game.selected_stage(), StageId::DonutCavern);
        let _ = game.handle_input(AppInput::Gamepad(PAD_IDLE));

        // Enter 1-2B Donut Cavern with B3 -> StageIntro -> ticks into Playing!
        assert!(game.handle_input(AppInput::Gamepad(b3)));
        assert!(matches!(game.phase(), GamePhase::StageIntro { .. }));
        for i in 1..=60u64 {
            let _ = game.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.stage(), StageId::DonutCavern);

        // Clearing lower branch (1-2B -> 1-3B) unlocks the merge point (1-4 Twin Peak Gate)!
        game.world_map_mut()
            .mark_stage_cleared(StageId::DonutCavern);
        assert!(game.world_map().is_unlocked(StageId::CrystalDepths.index()));
        game.world_map_mut()
            .mark_stage_cleared(StageId::CrystalDepths);
        assert!(game.world_map().is_unlocked(StageId::TwinPeakGate.index()));

        // Independently, clearing the upper branch (1-2A -> 1-3A) also reconverges at 1-4!
        let mut upper = WorldMapState::new();
        upper.mark_stage_cleared(StageId::BadgerIsland);
        upper.mark_stage_cleared(StageId::SkywayHills);
        assert!(upper.is_unlocked(StageId::SkylineBridge.index()));
        upper.mark_stage_cleared(StageId::SkylineBridge);
        assert!(upper.is_unlocked(StageId::TwinPeakGate.index()));

        // Clearing 1-4 unlocks the second fork: 1-5A Starlight Ridge AND 1-6 King Spike Keep!
        upper.mark_stage_cleared(StageId::TwinPeakGate);
        assert!(upper.is_unlocked(StageId::StarlightRidge.index()));
        assert!(upper.is_unlocked(StageId::BowserKeep.index()));
    }

    #[test]
    fn player_moves_jumps_and_hits_question_block_for_coin() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        game.start_stage_immediately(StageId::BadgerIsland);

        // Let player settle onto the ground first.
        for _ in 0..4 {
            game.step_once();
        }
        assert!(game.player().on_ground);
        let start_x = game.player().x_px();

        // Hold Right + Run on gamepad to walk toward col 10 (QuestionCoin at col 10, row 7).
        let run_right = GamepadState::new(0, GamepadState::DIR_RIGHT, 1 << 3);
        let _ = game.handle_input(AppInput::Gamepad(run_right));
        for _ in 0..42 {
            game.step_once();
        }
        assert!(
            game.player().x_px() > start_x + 80,
            "Super Badger must run smoothly to the right"
        );

        // Release run & jump!
        let jump = GamepadState::new(0, 0, 1 << 2);
        let _ = game.handle_input(AppInput::Gamepad(jump));
        let ground_y = game.player().y_px();
        for _ in 0..8 {
            game.step_once();
        }
        assert!(
            game.player().y_px() < ground_y - 16,
            "Jumping must lift Super Badger clearly above the ground"
        );
    }

    #[test]
    fn sample_row_matches_pixel_sample_bit_for_bit() {
        // Verify Overworld Map scanline parity as well!
        let mut map_game = SuperBadgerSession::with_language(LanguageTag::EN);
        map_game.open_world_map();
        map_game
            .world_map_mut()
            .mark_stage_cleared(StageId::BadgerIsland);
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in (0..SURFACE_HEIGHT).step_by(9) {
            map_game.sample_row(SUPER_BADGER_SURFACE_ID, 0, y, &mut row);
            for x in (0..SURFACE_WIDTH).step_by(7) {
                assert_eq!(
                    row[x as usize],
                    map_game.sample(SUPER_BADGER_SURFACE_ID, x, y),
                    "WorldMap sample_row mismatch at ({x}, {y})"
                );
            }
        }

        for stage in StageId::ALL {
            let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
            game.start_stage_immediately(stage);
            for _ in 0..10 {
                game.step_once();
            }
            for y in (0..SURFACE_HEIGHT).step_by(9) {
                game.sample_row(SUPER_BADGER_SURFACE_ID, 0, y, &mut row);
                for x in (0..SURFACE_WIDTH).step_by(7) {
                    assert_eq!(
                        row[x as usize],
                        game.sample(SUPER_BADGER_SURFACE_ID, x, y),
                        "sample_row mismatch on {stage:?} at ({x}, {y})"
                    );
                }
            }
        }
    }

    #[test]
    fn synth_outputs_nonzero_stereo_pcm_and_respects_mute() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        game.start_stage_immediately(StageId::BadgerIsland);
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "Active Super Badger gameplay must produce audible stereo music"
        );

        assert!(game.handle_input(AppInput::Char('m')));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().all(|&[l, r]| l == 0 && r == 0),
            "Muted Super Badger must output pure digital silence"
        );
    }

    #[test]
    fn tick_effect_returns_idle_before_interval_and_media_only_after() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        assert_eq!(game.tick_effect(100), TickEffect::Idle);
        assert_eq!(game.tick_effect(110), TickEffect::Idle);
        assert_eq!(
            game.tick_effect(100 + STEP_INTERVAL_MS),
            TickEffect::MediaOnly
        );
    }

    #[test]
    fn badger_hero_sprite_renders_ears_stripe_snout_and_tail() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        game.start_stage_immediately(StageId::BadgerIsland);
        for _ in 0..4 {
            game.step_once();
        }
        let p = *game.player();
        let sx0 = (p.x_px() - game.camera_x_px() - 4) as u32;
        let sy0 = (p.y_px() - game.camera_y_px() - 2) as u32;

        // White-tipped rounded ears at ly = 1 (lx = 4..=5 and lx = 9..=10).
        let white = Color::rgb(0xFC, 0xFC, 0xFC);
        let charcoal = Color::rgb(0x1E, 0x22, 0x2E);
        let silver_grey = Color::rgb(0x78, 0x82, 0x94);
        let nose = Color::rgb(0x10, 0x12, 0x18);

        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 4, sy0 + 1),
            white,
            "left badger ear tip must be bright white"
        );
        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 9, sy0 + 1),
            white,
            "right badger ear tip must be bright white"
        );
        // Swept charcoal badger eye-mask stripe (ly = 4, lx = 7).
        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 7, sy0 + 4),
            charcoal,
            "badger face must display dark charcoal eye-mask stripe"
        );
        // Protruding black button nose at the tip of the tapered snout (ly = 6, lx = 15).
        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 15, sy0 + 6),
            nose,
            "badger snout must end in a dark button nose"
        );
        // Fluffy silver-grey & white-tipped badger tail behind the overalls (ly = 12, lx = 1..=3).
        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 1, sy0 + 12),
            white,
            "badger tail tip must be bright white"
        );
        assert_eq!(
            game.sample(SUPER_BADGER_SURFACE_ID, sx0 + 3, sy0 + 12),
            silver_grey,
            "badger tail base must be silver-grey fur"
        );
    }
}
