//! # `astro-badger`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float Asteroids-style neon
//! vector space shooter (**Astro Badger**) for Badger OS:
//! - 1–2 player co-op (keyboard + Gamepad 0 for cyan P1 fighter; Gamepad 1 joins gold/orange P2).
//! - Fixed-point `Q8` physics with 32-step sin/cos lookup table, inertial thrust, hyperspace
//!   teleport, toroidal screen wrap-around, 3-tier splitting asteroids, wave progression, and
//!   hostile UFO saucers.
//! - Original 3-voice integer chiptune synthesizer (`AstroBadgerSynth`) implementing
//!   [`badger_abi::AudioSource`] (`48 kHz` stereo PCM).
//! - Procedural neon-vector [`badger_compositor::MediaSurfaceSource`] renderer + declarative
//!   [`badger_compositor::GameHud`] sidebar & overlays (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod engine;
mod entity;
mod math;
mod sound;
mod surface;

pub use engine::{AstroBadgerSession, GamePhase, DEFAULT_SEED, STEP_INTERVAL_MS};
pub use entity::{
    Asteroid, AsteroidSize, Bullet, BulletOwner, Ship, Spark, SparkKind, Ufo, MAX_ASTEROIDS,
    MAX_BULLETS, MAX_PLAYERS, MAX_SPARKS,
};
pub use math::{cos_fp, heading_vec, sin_fp, SURFACE_HEIGHT, SURFACE_WIDTH};
pub use sound::{AstroBadgerSynth, SoundEffect, SoundToggle};
pub use surface::ASTRO_BADGER_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, GamepadState, HudOverlay, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    #[test]
    fn session_fits_comfortably_within_stack_budget() {
        let size = core::mem::size_of::<AstroBadgerSession>();
        assert!(
            size <= 4096,
            "AstroBadgerSession is {size} bytes; must stay <= 4096 bytes for [Session; 3]"
        );
    }

    #[test]
    fn ship_rotates_thrusts_and_wraps_around_screen() {
        let mut game = AstroBadgerSession::new();
        let initial_angle = game.ship(0).expect("p1").angle();
        assert_eq!(initial_angle, 0);

        // Rotate clockwise and counter-clockwise
        assert!(game.handle_input(AppInput::ArrowRight));
        assert_eq!(game.ship(0).expect("p1").angle(), 1);
        assert!(game.handle_input(AppInput::ArrowLeft));
        assert_eq!(game.ship(0).expect("p1").angle(), 0);

        // Thrust straight up (heading 0 -> negative vy) until wrapping across top edge
        let start_y = game.ship(0).expect("p1").y_px();
        let mut wrapped = false;
        let mut prev_y = start_y;
        for _ in 0..160 {
            let _ = game.handle_input(AppInput::ArrowUp);
            assert!(game.step_tick());
            let cur_y = game.ship(0).expect("p1").y_px();
            if cur_y > prev_y + 100 {
                wrapped = true;
                break;
            }
            prev_y = cur_y;
        }
        assert!(wrapped, "ship thrusting upward must wrap around top edge");
    }

    #[test]
    fn firing_splits_large_asteroid_into_medium_then_small_and_clears_wave() {
        let mut game = AstroBadgerSession::new();
        let p1x = game.ship(0).expect("p1").x_px();
        let p1y = game.ship(0).expect("p1").y_px();

        // Place a single Large asteroid directly ahead of P1's nose (heading 0 = up)
        game.set_single_test_asteroid(p1x, p1y - 36, AsteroidSize::Large);
        assert_eq!(game.asteroid_count(), 1);
        assert_eq!(game.wave(), 1);

        assert!(game.handle_input(AppInput::Char(' ')));
        assert_eq!(game.bullet_count(), 1);

        // Step until bullet hits the Large asteroid -> splits into 2 Medium asteroids
        for _ in 0..15 {
            let _ = game.step_tick();
            if game.score() > 0 {
                break;
            }
        }
        assert_eq!(game.score(), AsteroidSize::Large.points());
        assert_eq!(game.asteroid_count(), 2);

        // Place a single Medium asteroid ahead -> splits into 2 Small
        game.set_single_test_asteroid(p1x, p1y - 30, AsteroidSize::Medium);
        for _ in 0..8 {
            let _ = game.step_tick();
        }
        assert!(game.handle_input(AppInput::Char(' ')));
        let score_before_med = game.score();
        for _ in 0..15 {
            let _ = game.step_tick();
            if game.score() > score_before_med {
                break;
            }
        }
        assert_eq!(
            game.score(),
            score_before_med + AsteroidSize::Medium.points()
        );
        assert_eq!(game.asteroid_count(), 2);

        // Place a single Small asteroid ahead -> destroying it clears the wave!
        game.set_single_test_asteroid(p1x, p1y - 28, AsteroidSize::Small);
        for _ in 0..8 {
            let _ = game.step_tick();
        }
        assert!(game.handle_input(AppInput::Char(' ')));
        let score_before_small = game.score();
        for _ in 0..15 {
            let _ = game.step_tick();
            if game.wave() > 1 {
                break;
            }
        }
        assert_eq!(
            game.score(),
            score_before_small + AsteroidSize::Small.points()
        );
        assert_eq!(
            game.wave(),
            2,
            "clearing last asteroid must advance to wave 2"
        );
        assert!(
            game.asteroid_count() >= 4,
            "wave 2 must spawn fresh asteroids"
        );
    }

    #[test]
    fn losing_all_lives_triggers_game_over_and_restart_preserves_high_score() {
        let mut game = AstroBadgerSession::new();
        let p1x = game.ship(0).expect("p1").x_px();
        let p1y = game.ship(0).expect("p1").y_px();

        // Score some points first by shooting a Small asteroid
        game.set_single_test_asteroid(p1x, p1y - 24, AsteroidSize::Small);
        assert!(game.handle_input(AppInput::Char(' ')));
        for _ in 0..15 {
            let _ = game.step_tick();
            if game.score() > 0 {
                break;
            }
        }
        let earned = game.score();
        assert!(earned >= 100);

        // Crash P1 until lives reach 0
        while game.phase() == GamePhase::Playing {
            // Wait for respawn if currently dead
            while !game.ship(0).expect("p1").is_alive() && game.phase() == GamePhase::Playing {
                let _ = game.step_tick();
            }
            if game.phase() != GamePhase::Playing {
                break;
            }
            game.clear_ship_invuln_for_test(0);
            let sx = game.ship(0).expect("p1").x_px();
            let sy = game.ship(0).expect("p1").y_px();
            game.set_single_test_asteroid(sx, sy, AsteroidSize::Large);
            let _ = game.step_tick();
        }

        assert_eq!(game.phase(), GamePhase::GameOver);
        assert_eq!(game.lives(), 0);
        let best = game.high_score();
        assert!(best >= earned);

        // Restart via confirm resets score/wave/lives while preserving high score
        assert!(game.handle_confirm());
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.score(), 0);
        assert_eq!(game.wave(), 1);
        assert_eq!(game.lives(), 3);
        assert_eq!(game.high_score(), best);
    }

    #[test]
    fn gamepad_controls_p1_and_joins_p2_coop() {
        let mut game = AstroBadgerSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        assert_eq!(game.player_count(), 1);

        let idle0 = GamepadState::new(0, 0, 0);

        // P1 rotate right + thrust + fire via gamepad 0
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0
        ))));
        assert_eq!(game.ship(0).expect("p1").angle(), 1);
        let _ = game.handle_input(AppInput::Gamepad(idle0));

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 1))));
        assert!(game.bullet_count() >= 1);
        let _ = game.handle_input(AppInput::Gamepad(idle0));

        // Pause & resume via Start (B10 -> bit 9)
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Paused);
        let _ = game.handle_input(AppInput::Gamepad(idle0));
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Playing);
        let _ = game.handle_input(AppInput::Gamepad(idle0));

        // Mute via R1 (B6 -> bit 5)
        assert_eq!(game.sound_toggle(), SoundToggle::Enabled);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 5))));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);

        // Connecting Gamepad 1 joins P2 in co-op
        game.set_connected_gamepads(0b0011);
        assert_eq!(game.player_count(), 2);
        assert!(game.ship(1).expect("p2").is_alive());

        // P2 rotates left via Gamepad 1
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT,
            0
        ))));
        assert_eq!(game.ship(1).expect("p2").angle(), 31);
    }

    #[test]
    fn renderer_hud_and_audio_produce_valid_output() {
        let mut game = AstroBadgerSession::with_language(LanguageTag::DE);
        assert_eq!(game.language(), LanguageTag::DE);
        assert!(game.game_hud(ASTRO_BADGER_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());

        // Pause overlay banner check
        assert!(game.handle_input(AppInput::Char('p')));
        assert_eq!(game.phase(), GamePhase::Paused);
        let paused_hud = game.game_hud(ASTRO_BADGER_SURFACE_ID).expect("hud");
        assert!(matches!(
            paused_hud.overlay(),
            Some(HudOverlay::Banner { .. })
        ));
        assert!(game.handle_input(AppInput::Char('p')));
        assert_eq!(game.phase(), GamePhase::Playing);

        // Advance a few ticks and verify non-uniform rendered surface
        let _ = game.handle_input(AppInput::Char(' '));
        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        assert_eq!(game.tick_effect(1_025), TickEffect::MediaOnly);

        let bg = game.sample(ASTRO_BADGER_SURFACE_ID, 0, 0);
        let mut distinct = 0u32;
        for y in (0..SURFACE_HEIGHT).step_by(4) {
            for x in (0..SURFACE_WIDTH).step_by(4) {
                if game.sample(ASTRO_BADGER_SURFACE_ID, x, y) != bg {
                    distinct += 1;
                }
            }
        }
        assert!(
            distinct > 30,
            "surface must render visible ship, asteroids, and starfield (got {distinct})"
        );

        // Audio PCM non-silence when enabled, silence when muted
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));

        assert!(game.handle_input(AppInput::Char('m')));
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));
    }
}
