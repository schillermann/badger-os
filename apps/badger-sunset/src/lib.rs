//! # `badger-sunset`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float Super-Scaler 3D coastal
//! sunset arcade racer (**Badger Sunset**) for Badger OS:
//! - True Super-Scaler 3D perspective highway via
//!   [`badger_compositor::MediaSurfaceSource::sample_row`] with sweeping curves, rolling hills,
//!   striped sunset OutRun sun, two-layer parallax horizons (ocean shimmer, canyon mesas,
//!   synthwave city skyline), depth-sorted roadside billboards & NPC traffic, and a cherry-red
//!   convertible driven by Badger.
//! - Classic 5-tier branching route pyramid (`15` stages across `7` biomes) with visual Left/Right
//!   fork splits, `+TIME BONUS` checkpoints, LOW/HIGH gear shifting, and 5 finale goals (`A..E`).
//! - 1–4 player local splitscreen (`320×200` 1P, `320×99` 2P top/bottom, `159×99` 3P/4P 2×2 quad)
//!   with depth-sorted rival player convertibles, per-viewport telemetry HUD, and hot-plug USB
//!   gamepad support (`GamepadState`).
//! - 48 kHz integer stereo 80s car radio with 3 selectable original synthwave stations
//!   (`FM1 CRUISE`, `FM2 BREEZE`, `FM3 NEON`, `RADIO OFF`), sports-car engine roar, tire drift
//!   screech, and arcade SFX implementing [`badger_abi::AudioSource`].

#![no_std]
#![forbid(unsafe_code)]

pub mod engine;
pub mod math;
pub mod sound;
mod sprites;
pub mod stage;
mod surface;
mod viewport;

pub use engine::{
    BadgerSunsetSession, ControllerKind, DriverState, GamePhase, MAX_PLAYERS, STEP_INTERVAL_MS,
};
pub use math::{cos_q8, sin_q8, SURFACE_HEIGHT, SURFACE_WIDTH};
pub use sound::{BadgerSunsetSynth, RadioStation, SoundToggle, SunsetSfx};
pub use stage::{
    BiomeKind, BiomePalette, CarKind, PropKind, RoadProp, StageNode, TrafficCar, DRAW_DISTANCE_M,
    FORK_ZONE_M, MAX_PROPS, MAX_TRAFFIC, OUTER_SHOULDER_Q8, ROAD_HALF_WIDTH_Q8, STAGE_LENGTH_M,
    TOTAL_TIERS,
};
pub use surface::BADGER_SUNSET_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, Color, GamepadState, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    #[test]
    fn session_fits_comfortably_within_stack_budget() {
        let size = core::mem::size_of::<BadgerSunsetSession>();
        assert!(
            size <= 4096,
            "BadgerSunsetSession is {size} bytes; must stay <= 4096 bytes for [Session; 3]"
        );
    }

    #[test]
    fn high_gear_reaches_higher_top_speed_than_low_gear() {
        let mut high = BadgerSunsetSession::new();
        assert!(high.is_high_gear());
        for _ in 0..220 {
            high.set_single_test_traffic(CarKind::Empty, 0, 0);
            if high.player_x_q8() > 140 {
                let _ = high.handle_input(AppInput::ArrowLeft);
            } else if high.player_x_q8() < -140 {
                let _ = high.handle_input(AppInput::ArrowRight);
            }
            high.step_tick();
        }

        let mut low = BadgerSunsetSession::new();
        assert!(low.handle_input(AppInput::Char(' ')));
        assert!(!low.is_high_gear());
        for _ in 0..220 {
            low.set_single_test_traffic(CarKind::Empty, 0, 0);
            if low.player_x_q8() > 140 {
                let _ = low.handle_input(AppInput::ArrowLeft);
            } else if low.player_x_q8() < -140 {
                let _ = low.handle_input(AppInput::ArrowRight);
            }
            low.step_tick();
        }

        assert!(
            high.speed_kmh() > low.speed_kmh() + 60,
            "HIGH gear ({} km/h) must exceed LOW gear ({} km/h)",
            high.speed_kmh(),
            low.speed_kmh()
        );
    }

    #[test]
    fn fork_choice_branches_left_or_right_and_extends_timer() {
        // Left branch: Sunset Beach (0,0) -> Palm Blvd (1,0)
        let mut left_run = BadgerSunsetSession::new();
        left_run.set_distance_m(STAGE_LENGTH_M - 30);
        let timer_before = left_run.timer_tenths();
        for _ in 0..80 {
            if left_run.player_x_q8() > -700 {
                let _ = left_run.handle_input(AppInput::ArrowLeft);
            }
            left_run.step_tick();
            if left_run.stages_cleared() > 0 {
                break;
            }
        }
        assert_eq!(left_run.stage(), StageNode::new(1, 0));
        assert_eq!(left_run.stages_cleared(), 1);
        assert!(
            left_run.timer_tenths() > timer_before,
            "crossing checkpoint must award time extension"
        );

        // Right branch: Sunset Beach (0,0) -> Red Canyon (1,1)
        let mut right_run = BadgerSunsetSession::new();
        right_run.set_distance_m(STAGE_LENGTH_M - 30);
        for _ in 0..80 {
            if right_run.player_x_q8() < 700 {
                let _ = right_run.handle_input(AppInput::ArrowRight);
            }
            right_run.step_tick();
            if right_run.stages_cleared() > 0 {
                break;
            }
        }
        assert_eq!(right_run.stage(), StageNode::new(1, 1));
        assert_eq!(right_run.stages_cleared(), 1);
    }

    #[test]
    fn crossing_tier_five_goal_finishes_run() {
        let mut game = BadgerSunsetSession::new();
        game.jump_to_stage(StageNode::new(4, 3)); // Goal D Neon
        game.set_distance_m(STAGE_LENGTH_M - 20);
        for _ in 0..40 {
            game.step_tick();
            if game.phase() == GamePhase::Finished {
                break;
            }
        }
        assert_eq!(game.phase(), GamePhase::Finished);
        assert_eq!(game.stage().goal_letter(), 'D');
    }

    #[test]
    fn traffic_overtake_awards_bonus_and_collision_triggers_crash() {
        let mut pass = BadgerSunsetSession::new();
        // Accelerate above 110 km/h while staying centered on the highway.
        for _ in 0..80 {
            pass.set_single_test_traffic(CarKind::Empty, 0, 0);
            if pass.player_x_q8() > 120 {
                let _ = pass.handle_input(AppInput::ArrowLeft);
            } else if pass.player_x_q8() < -120 {
                let _ = pass.handle_input(AppInput::ArrowRight);
            }
            pass.step_tick();
        }
        // Place traffic in right lane while player holds left lane.
        pass.set_single_test_traffic(CarKind::Coupe, 8, 640);
        for _ in 0..30 {
            if pass.player_x_q8() > -450 {
                let _ = pass.handle_input(AppInput::ArrowLeft);
            }
            pass.step_tick();
        }
        assert!(
            pass.overtakes() >= 1,
            "cleanly passing traffic must count an overtake"
        );

        // Head-on rear-end collision triggers crash spinout.
        let mut crash = BadgerSunsetSession::new();
        crash.set_single_test_traffic(CarKind::Van, 2, crash.player_x_q8() as i16);
        crash.step_tick();
        assert!(
            crash.crash_timer() > 0,
            "rear-ending traffic must trigger crash spinout"
        );
    }

    #[test]
    fn radio_cycles_stations_and_audio_source_generates_stereo_pcm() {
        let mut game = BadgerSunsetSession::new();
        assert_eq!(game.radio_station(), RadioStation::SunsetCruise);
        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.radio_station(), RadioStation::CoastlineBreeze);
        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.radio_station(), RadioStation::NeonMidnight);
        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.radio_station(), RadioStation::Off);
        assert!(game.handle_input(AppInput::Char('r')));
        assert_eq!(game.radio_station(), RadioStation::SunsetCruise);

        // Verify non-silent stereo synthesis when enabled.
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "enabled synth must emit non-zero stereo PCM"
        );

        // Verify silence when muted.
        assert!(game.handle_input(AppInput::Char('m')));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().all(|&[l, r]| l == 0 && r == 0),
            "muted synth must emit pure silence"
        );
    }

    #[test]
    fn renderer_samples_full_frame_and_hud_cleanly() {
        let mut game = BadgerSunsetSession::with_language(LanguageTag::DE);
        assert_eq!(game.tick_effect(100), TickEffect::Idle);
        assert_eq!(game.tick_effect(150), TickEffect::MediaOnly);

        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut distinct_seen = false;
        for y in 0..SURFACE_HEIGHT {
            game.sample_row(BADGER_SUNSET_SURFACE_ID, 0, y, &mut row);
            if row[0] != row[SURFACE_WIDTH as usize / 2] {
                distinct_seen = true;
            }
        }
        assert!(distinct_seen, "rendered frame must contain varied scenery");

        // Verify HUD & Gamepad pause/restart lifecycle.
        assert!(game.game_hud(BADGER_SUNSET_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());
        let start_pad = GamepadState::new(0, 0, 1 << 9); // B10 (1-based button 10)
        assert!(game.handle_input(AppInput::Gamepad(start_pad)));
        assert_eq!(game.phase(), GamePhase::Paused);
    }

    #[test]
    fn multiplayer_assigns_up_to_four_players_and_routes_independent_gamepads() {
        let mut game = BadgerSunsetSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        assert_eq!(game.human_player_count(), 4);
        for slot in 0..MAX_PLAYERS {
            assert_eq!(
                game.driver(slot).controller(),
                ControllerKind::Gamepad(slot as u8)
            );
        }

        // Player 2 shifts to LOW gear (B2 = bit 1) and steers right; Player 1 stays HIGH & steers left.
        let p1_left = GamepadState::new(0, GamepadState::DIR_LEFT, 1 << 2); // B3 gas + left
        let p2_right_gear = GamepadState::new(1, GamepadState::DIR_RIGHT, (1 << 1) | (1 << 2)); // B2 gear + B3 gas + right
        let _ = game.handle_input(AppInput::Gamepad(p1_left));
        assert!(game.handle_input(AppInput::Gamepad(p2_right_gear)));
        assert!(game.driver(0).is_high_gear());
        assert!(!game.driver(1).is_high_gear());

        let p1_x_before = game.driver(0).x_q8();
        let p2_x_before = game.driver(1).x_q8();
        for _ in 0..20 {
            game.step_tick();
        }
        assert!(
            game.driver(0).x_q8() < p1_x_before,
            "P1 must steer left independently"
        );
        assert!(
            game.driver(1).x_q8() > p2_x_before,
            "P2 must steer right independently"
        );
    }

    #[test]
    fn splitscreen_renders_1p_2p_3p_and_4p_modes_cleanly() {
        for (mask, expected_players) in [(0b0000, 1u8), (0b0011, 2), (0b0111, 3), (0b1111, 4)] {
            let mut game = BadgerSunsetSession::with_language_and_gamepads(LanguageTag::EN, mask);
            assert_eq!(game.human_player_count(), expected_players);
            for _ in 0..16 {
                game.step_tick();
            }

            let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            let mut varied = false;
            for y in 0..SURFACE_HEIGHT {
                game.sample_row(BADGER_SUNSET_SURFACE_ID, 0, y, &mut row);
                if row[8] != row[SURFACE_WIDTH as usize - 8] {
                    varied = true;
                }
            }
            assert!(
                varied,
                "splitscreen mask {mask:#06b} ({expected_players}P) must render non-blank frames"
            );
            assert!(game.game_hud(BADGER_SUNSET_SURFACE_ID).is_some());
        }
    }

    #[test]
    fn hot_plugging_gamepads_expands_player_count_and_tracks_winner() {
        let mut game = BadgerSunsetSession::new();
        assert_eq!(game.human_player_count(), 1);
        game.set_connected_gamepads(0b0101);
        assert_eq!(game.human_player_count(), 2);
        assert_eq!(game.driver(0).controller(), ControllerKind::Gamepad(0));
        assert_eq!(game.driver(1).controller(), ControllerKind::Gamepad(2));

        // Jump to Tier-5 Goal and verify winner is recorded on finish.
        game.jump_to_stage(StageNode::new(4, 2));
        game.set_distance_m(STAGE_LENGTH_M - 15);
        for _ in 0..40 {
            game.step_tick();
            if game.phase() == GamePhase::Finished {
                break;
            }
        }
        assert_eq!(game.phase(), GamePhase::Finished);
        assert!(game.winner_slot().is_some());
    }
}
