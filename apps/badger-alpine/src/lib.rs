//! # `badger-alpine`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float 3D pseudo-3D alpine
//! downhill skiing arcade game (**Badger Alpine**) for Badger OS:
//! - True Super-Scaler 3D perspective snow slope via
//!   [`badger_compositor::MediaSurfaceSource::sample_row`] with rolling hills/crests, dynamic
//!   camera pitch & carving roll, two-layer parallax snow-capped alpine peaks, twin fresh ski
//!   carve tracks, depth-sorted 3D billboards (pine trees, boulders, slalom gates, jump ramps,
//!   glazed ice patches, and the checkered finish arch), and an expressive Badger skier with
//!   dynamic snow spray.
//! - Authentic downhill progression across 3 steeper mountains (`Badger Ridge`, `Glacier Run`,
//!   `Yeti Summit`) where speed and obstacle density continuously escalate until you cross the
//!   finish arch.
//! - 48 kHz integer stereo alpine wind, ski-carve snow hiss, and arcade SFX synthesizer
//!   (`BadgerAlpineSynth`) implementing [`badger_abi::AudioSource`].

#![no_std]
#![forbid(unsafe_code)]

pub mod course;
pub mod engine;
pub mod math;
pub mod render;
pub mod sound;

pub use course::{
    CourseId, CourseObject, ObjectKind, DRAW_DISTANCE_M, MAX_OBJECTS, OUTER_WALL_Q8,
    PISTE_HALF_WIDTH_Q8,
};
pub use engine::{BadgerAlpineSession, GamePhase, STEP_INTERVAL_MS};
pub use math::{cos_q8, sin_q8, SURFACE_HEIGHT, SURFACE_WIDTH};
pub use render::BADGER_ALPINE_SURFACE_ID;
pub use sound::{AlpineSfx, BadgerAlpineSynth, SoundToggle};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, Color, GamepadState, MediaSurfaceSource, TickEffect,
    };

    use super::*;

    #[test]
    fn session_fits_comfortably_within_stack_budget() {
        let size = core::mem::size_of::<BadgerAlpineSession>();
        assert!(
            size <= 4096,
            "BadgerAlpineSession is {size} bytes; must stay <= 4096 bytes for [Session; 3]"
        );
    }

    #[test]
    fn speed_escalates_toward_finish_and_tuck_boosts_even_faster() {
        let mut cruise = BadgerAlpineSession::new();
        let initial_kmh = cruise.speed_kmh();
        // Keep the skier roughly centered on the groomed piste so we measure pure downhill
        // gravity escalation from start toward the finish line.
        for _ in 0..1_200 {
            cruise.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            if cruise.player_x_q8() > 120 {
                let _ = cruise.handle_input(AppInput::ArrowLeft);
            } else if cruise.player_x_q8() < -120 {
                let _ = cruise.handle_input(AppInput::ArrowRight);
            }
            assert!(cruise.step_tick());
        }
        let mid_kmh = cruise.speed_kmh();
        assert!(
            mid_kmh >= initial_kmh + 15,
            "downhill speed must escalate toward finish: start={initial_kmh}, mid={mid_kmh}"
        );

        // Aero tuck (Hocke) must accelerate higher than normal cruise.
        let mut tuck = BadgerAlpineSession::new();
        assert!(tuck.handle_input(AppInput::ArrowDown));
        for _ in 0..120 {
            tuck.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            assert!(tuck.step_tick());
        }
        let mut upright = BadgerAlpineSession::new();
        for _ in 0..120 {
            upright.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            assert!(upright.step_tick());
        }
        assert!(
            tuck.speed_kmh() > upright.speed_kmh(),
            "aero tuck ({}) must be faster than upright ({})",
            tuck.speed_kmh(),
            upright.speed_kmh()
        );
    }

    #[test]
    fn carving_left_and_right_steers_and_leans_skier() {
        let mut game = BadgerAlpineSession::new();
        assert!(game.handle_input(AppInput::ArrowRight));
        for _ in 0..5 {
            game.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            game.step_tick();
        }
        assert!(game.player_x_q8() > 0, "carving right must move +X");
        assert!(game.lean_q8() > 0, "carving right must lean right");

        for _ in 0..8 {
            assert!(game.handle_input(AppInput::ArrowLeft));
            game.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            game.step_tick();
        }
        assert!(game.lean_q8() < 0, "carving left must lean left");
    }

    #[test]
    fn slalom_gate_awards_points_combo_and_speed_boost() {
        let mut game = BadgerAlpineSession::new();
        game.set_single_test_object(ObjectKind::SlalomGate, 2, 0, 120);
        let speed_before = game.speed_q8();
        for _ in 0..12 {
            game.step_tick();
        }
        assert_eq!(game.gates_cleared(), 1);
        assert_eq!(game.gate_combo(), 1);
        assert!(game.score() >= 300);
        assert!(game.speed_q8() > speed_before);
    }

    #[test]
    fn jumping_clears_boulder_while_grounded_crash_costs_life() {
        // 1. Jumping cleanly over a boulder.
        let mut jumper = BadgerAlpineSession::new();
        jumper.set_single_test_object(ObjectKind::Boulder, 3, 0, 48);
        assert!(jumper.handle_input(AppInput::Char(' ')));
        for _ in 0..18 {
            jumper.step_tick();
        }
        assert_eq!(jumper.lives(), 3, "jumping over boulder must not crash");
        assert_eq!(jumper.crash_timer(), 0);

        // 2. Grounded collision with a pine tree triggers crash and loses a life.
        let mut crasher = BadgerAlpineSession::new();
        crasher.set_single_test_object(ObjectKind::PineTree, 2, 0, 48);
        for _ in 0..12 {
            crasher.step_tick();
        }
        assert_eq!(crasher.lives(), 2, "hitting pine tree must lose 1 life");
        assert!(crasher.crash_timer() > 0);
    }

    #[test]
    fn jump_ramp_launches_skier_airborne() {
        let mut game = BadgerAlpineSession::new();
        game.set_single_test_object(ObjectKind::JumpRamp, 2, 0, 80);
        let mut peaked = 0;
        for _ in 0..20 {
            game.step_tick();
            peaked = peaked.max(game.jump_y_q8());
        }
        assert!(peaked > 100, "jump ramp must launch skier high into air");
        assert!(game.score() >= 200);
    }

    #[test]
    fn crossing_finish_arch_completes_course_and_advances_to_next_mountain() {
        let mut game = BadgerAlpineSession::with_language(LanguageTag::DE);
        assert_eq!(game.course(), CourseId::BadgerRidge);
        // Cruise all the way to the finish arch without obstacles.
        for _ in 0..4_000 {
            if game.phase() == GamePhase::Finished {
                break;
            }
            game.set_single_test_object(ObjectKind::Empty, 0, 0, 0);
            game.step_tick();
        }
        assert_eq!(game.phase(), GamePhase::Finished);
        assert_eq!(game.remaining_m(), 0);
        assert!(game.best_time_ms() > 0);
        assert!(game.score() >= 1_500);

        // Pressing Enter advances to Course 2 (`GlacierRun`) while carrying score.
        let prev_score = game.score();
        assert!(game.handle_input(AppInput::Enter));
        assert_eq!(game.course(), CourseId::GlacierRun);
        assert_eq!(game.phase(), GamePhase::Playing);
        assert_eq!(game.score(), prev_score);
    }

    #[test]
    fn sample_row_matches_sample_and_hud_is_published() {
        let mut game = BadgerAlpineSession::new();
        let pad = GamepadState::new(0, GamepadState::DIR_RIGHT, 1 << 1);
        assert!(game.handle_input(AppInput::Gamepad(pad)));
        assert_eq!(game.tick_effect(0), TickEffect::Idle);
        assert_eq!(game.tick_effect(50), TickEffect::MediaOnly);

        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        for y in [10u32, 50, 80, 140, 168, 195] {
            game.sample_row(BADGER_ALPINE_SURFACE_ID, 0, y, &mut row);
            for x in (0..SURFACE_WIDTH).step_by(17) {
                assert_eq!(
                    row[x as usize],
                    game.sample(BADGER_ALPINE_SURFACE_ID, x, y),
                    "sample_row must match sample at ({x}, {y})"
                );
            }
        }

        assert!(game.game_hud(BADGER_ALPINE_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());
    }

    #[test]
    fn audio_synth_generates_stereo_pcm_and_respects_mute() {
        let mut game = BadgerAlpineSession::new();
        game.step_tick();
        let mut pcm = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "active skiing must produce non-zero wind/carve audio"
        );

        assert!(game.handle_input(AppInput::Char('m')));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);
        let mut muted_pcm = [[0i16; 2]; 128];
        game.mix_stereo_i16(&mut muted_pcm);
        assert!(
            muted_pcm.iter().all(|&[l, r]| l == 0 && r == 0),
            "muted synth must emit silence"
        );
    }
}
