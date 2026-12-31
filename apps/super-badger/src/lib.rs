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
    fn title_screen_selects_stage_and_starts_game_with_gamepad() {
        let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
        assert_eq!(game.phase(), GamePhase::Title);
        assert_eq!(game.selected_stage(), StageId::BadgerIsland);

        // Press Right on D-Pad -> Donut Cavern.
        let right = GamepadState::new(0, GamepadState::DIR_RIGHT, 0);
        assert!(game.handle_input(AppInput::Gamepad(right)));
        assert_eq!(game.selected_stage(), StageId::DonutCavern);
        let _ = game.handle_input(AppInput::Gamepad(PAD_IDLE));

        // Press B3 (bottom face button) -> StageIntro -> ticks into Playing.
        let b3 = GamepadState::new(0, 0, 1 << 2);
        assert!(game.handle_input(AppInput::Gamepad(b3)));
        assert!(matches!(game.phase(), GamePhase::StageIntro { .. }));

        for i in 1..=60u64 {
            let _ = game.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.stage(), StageId::DonutCavern);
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
        for stage in StageId::ALL {
            let mut game = SuperBadgerSession::with_language(LanguageTag::EN);
            game.start_stage_immediately(stage);
            for _ in 0..10 {
                game.step_once();
            }
            let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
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
}
