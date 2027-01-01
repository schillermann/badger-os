//! # `badger-smash`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float Windjammers / Cyber-Pong
//! high-speed arcade disc-arena game (**Badger Smash**) for Badger OS:
//! - `320 × 200` retro-arcade synth court (`court`) with outer **3-PT** yellow zones, center
//!   **5-PT** crimson/gold bullseye zones, neon bounce rails, and 8.8 fixed-point disc kinematics.
//! - 1P vs. fair CPU opponent or 2P local multiplayer via USB Gamepad 1, with Power Smash curved
//!   shots, speed-burst Dash with cooldown, and glowing 6-frame disc comet trail (`engine`).
//! - Original 3-voice integer upbeat arcade sports synthesizer (`BadgerSmashSynth`) implementing
//!   [`badger_abi::AudioSource`] (`48 kHz` stereo PCM).
//! - Zero-framebuffer-RAM procedural [`badger_compositor::MediaSurfaceSource`] renderer +
//!   declarative [`badger_compositor::GameHud`] sidebar & banners (`EN`/`DE`).

#![no_std]
#![forbid(unsafe_code)]

mod court;
mod engine;
mod sound;
mod surface;

pub use court::{
    clamp_player_fp, fp_to_px, goal_zone_for_y, px_to_fp, CourtZone, COURT_BOTTOM, COURT_CENTER_Y,
    COURT_LEFT, COURT_RIGHT, COURT_TOP, DISC_RADIUS_PX, FIVE_PT_BOTTOM, FIVE_PT_TOP, FP_ONE,
    FP_SHIFT, NET_X, P1_MAX_X, P1_MIN_X, P2_MAX_X, P2_MIN_X, PLAYER_MAX_Y, PLAYER_MIN_Y,
    PLAYER_RADIUS_PX, SURFACE_HEIGHT, SURFACE_WIDTH,
};
pub use engine::{BadgerSmashSession, GamePhase, STEP_INTERVAL_MS, TRAIL_LEN, WINNING_SCORE};
pub use sound::{BadgerSmashSynth, SoundEffect, SoundToggle};
pub use surface::BADGER_SMASH_SURFACE_ID;

#[cfg(test)]
mod tests {
    use core::mem::size_of;

    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{AppInput, ArcadeGame, GamepadState, MediaSurfaceSource, TickEffect};

    use super::*;

    #[test]
    fn session_struct_fits_comfortably_on_stack() {
        assert!(
            size_of::<BadgerSmashSession>() < 3 * 1024,
            "BadgerSmashSession must stay compact (< 3 KiB), got {} bytes",
            size_of::<BadgerSmashSession>()
        );
    }

    #[test]
    fn serve_transitions_to_playing_and_launches_disc() {
        let mut game = BadgerSmashSession::new();
        assert!(matches!(game.phase(), GamePhase::Serve { server: 0, .. }));

        for _ in 0..40 {
            game.step_tick();
            if game.phase() == GamePhase::Playing {
                break;
            }
        }
        assert_eq!(game.phase(), GamePhase::Playing);
        let (_, _, vx, _, _) = game.disc_state_snapshot();
        assert!(vx > 0, "P1 serve must launch disc toward P2 side");
    }

    #[test]
    fn player_movement_clamps_to_half_court() {
        let mut game = BadgerSmashSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);

        // Push P1 hard right toward center net and hard up toward top rail.
        for _ in 0..80 {
            let _ = game.handle_input(AppInput::ArrowRight);
            let _ = game.handle_input(AppInput::ArrowUp);
        }
        let (p1x, p1y) = game.player_pos_px(0);
        assert!(
            p1x <= P1_MAX_X,
            "P1 must remain on left half-court, got x={p1x}"
        );
        assert!(
            (PLAYER_MIN_Y..=PLAYER_MAX_Y).contains(&p1y),
            "P1 Y must stay within rails, got y={p1y}"
        );

        // Push P2 hard left via Gamepad 1 toward center net.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT | GamepadState::DIR_DOWN,
            0
        ))));
        for _ in 0..80 {
            game.step_tick();
        }
        let (p2x, p2y) = game.player_pos_px(1);
        assert!(
            p2x >= P2_MIN_X,
            "P2 must remain on right half-court, got x={p2x}"
        );
        assert!(
            (PLAYER_MIN_Y..=PLAYER_MAX_Y).contains(&p2y),
            "P2 Y must stay within rails, got y={p2y}"
        );
    }

    #[test]
    fn disc_reflects_off_athlete_and_increments_rally() {
        let mut game = BadgerSmashSession::new();
        let (p1x, p1y) = game.player_pos_px(0);
        game.set_test_disc(p1x + 10, p1y, -800, 0, Some(1));
        assert_eq!(game.rally(), 0);

        game.step_tick();
        let (_, _, vx, _, is_super) = game.disc_state_snapshot();
        assert!(vx > 0, "disc hitting P1 must rebound rightward");
        assert!(!is_super, "normal hit without smash window is not super");
        assert_eq!(game.rally(), 1);
    }

    #[test]
    fn disc_bounces_off_top_and_bottom_neon_rails() {
        let mut game = BadgerSmashSession::new();
        game.set_test_disc(160, COURT_TOP + DISC_RADIUS_PX + 1, 512, -768, Some(0));

        game.step_tick();
        let (_, y_top, _, vy_after_top, _) = game.disc_state_snapshot();
        assert!(vy_after_top > 0, "top rail must invert upward velocity");
        assert!(y_top >= COURT_TOP + DISC_RADIUS_PX);

        game.set_test_disc(160, COURT_BOTTOM - DISC_RADIUS_PX - 1, 512, 768, Some(0));
        game.step_tick();
        let (_, y_bot, _, vy_after_bot, _) = game.disc_state_snapshot();
        assert!(
            vy_after_bot < 0,
            "bottom rail must invert downward velocity"
        );
        assert!(y_bot <= COURT_BOTTOM - DISC_RADIUS_PX);
    }

    #[test]
    fn power_smash_produces_super_curved_high_speed_shot() {
        let mut game = BadgerSmashSession::new();
        let (p1x, p1y) = game.player_pos_px(0);
        game.set_test_disc(p1x + 11, p1y, -768, 0, Some(1));

        // Activate P1 Power Smash window right before impact.
        assert!(game.handle_input(AppInput::Char(' ')));
        game.step_tick();
        let (_, _, vx, vy1, is_super) = game.disc_state_snapshot();
        assert!(
            is_super,
            "hitting during smash window must ignite Power Smash"
        );
        assert!(vx >= 1_500, "Power Smash must launch at blazing speed");

        // Advance one more tick and verify curve bends vy.
        game.step_tick();
        let (_, _, _, vy2, _) = game.disc_state_snapshot();
        assert_ne!(vy1, vy2, "Power Smash must apply curve acceleration");
    }

    #[test]
    fn dash_burst_moves_fast_and_enforces_cooldown() {
        let mut game = BadgerSmashSession::new();
        let (x0, _) = game.player_pos_px(0);
        assert_eq!(game.player_dash_cooldown(0), 0);

        assert!(game.handle_input(AppInput::Char('x')));
        assert!(game.player_dash_cooldown(0) > 0);
        // Immediate second dash must be rejected while on cooldown.
        assert!(!game.handle_input(AppInput::Char('x')));

        for _ in 0..5 {
            game.step_tick();
        }
        let (x1, _) = game.player_pos_px(0);
        assert!(
            x1 - x0 >= 18,
            "dash burst must cover significant distance quickly, delta={}",
            x1 - x0
        );

        // Wait out cooldown and confirm dash becomes available again.
        for _ in 0..30 {
            game.step_tick();
        }
        assert_eq!(game.player_dash_cooldown(0), 0);
        assert!(game.handle_input(AppInput::Char('x')));
    }

    #[test]
    fn three_point_and_five_point_goal_zones_award_exact_points() {
        let mut game = BadgerSmashSession::new();

        // Shoot into P2's outer 3-PT top goal zone.
        game.set_test_disc(COURT_RIGHT - 4, COURT_TOP + 16, 1_024, 0, Some(0));
        game.step_tick();
        assert_eq!(game.scores(), [3, 0]);
        assert!(matches!(
            game.phase(),
            GamePhase::Goal {
                scorer: 0,
                points: 3,
                ..
            }
        ));

        // Let Goal celebration finish into Serve.
        for _ in 0..60 {
            game.step_tick();
            if matches!(game.phase(), GamePhase::Serve { server: 1, .. }) {
                break;
            }
        }
        assert!(matches!(game.phase(), GamePhase::Serve { server: 1, .. }));

        // Shoot into P1's center 5-PT bullseye goal zone.
        game.set_test_disc(COURT_LEFT + 4, COURT_CENTER_Y, -1_024, 0, Some(1));
        game.step_tick();
        assert_eq!(game.scores(), [3, 5]);
        assert!(matches!(
            game.phase(),
            GamePhase::Goal {
                scorer: 1,
                points: 5,
                ..
            }
        ));
    }

    #[test]
    fn reaching_winning_score_ends_match_and_restart_resets() {
        let mut game = BadgerSmashSession::new();
        game.set_test_scores(WINNING_SCORE - 5, 6);
        game.set_test_disc(COURT_RIGHT - 4, COURT_CENTER_Y, 1_024, 0, Some(0));
        game.step_tick();

        assert_eq!(game.scores(), [WINNING_SCORE, 6]);
        assert_eq!(game.phase(), GamePhase::MatchOver { winner: 0 });
        assert!(!game.step_tick(), "MatchOver must freeze simulation");

        assert!(game.handle_confirm());
        assert_eq!(game.scores(), [0, 0]);
        assert!(matches!(game.phase(), GamePhase::Serve { server: 0, .. }));
    }

    #[test]
    fn two_player_gamepad_controls_pause_and_mute() {
        let mut game = BadgerSmashSession::with_language_and_gamepads(LanguageTag::DE, 0b0011);
        assert!(game.is_two_player());
        assert_eq!(game.language(), LanguageTag::DE);

        // Start button (B10) on Gamepad 0 pauses and resumes.
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert_eq!(game.phase(), GamePhase::Paused);
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));

        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 9))));
        assert!(matches!(game.phase(), GamePhase::Serve { .. }));
        let _ = game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));

        // R1 (B6) on Gamepad 0 toggles mute.
        assert_eq!(game.sound_toggle(), SoundToggle::Enabled);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 1 << 5))));
        assert_eq!(game.sound_toggle(), SoundToggle::Muted);

        // Gamepad 1 moves P2 upward.
        let (_, p2y0) = game.player_pos_px(1);
        assert!(game.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_UP,
            0
        ))));
        for _ in 0..5 {
            game.step_tick();
        }
        let (_, p2y1) = game.player_pos_px(1);
        assert!(p2y1 < p2y0, "Gamepad 1 D-Pad Up must move P2 upward");
    }

    #[test]
    fn renderer_hud_and_audio_produce_valid_output() {
        let mut game = BadgerSmashSession::new();
        assert!(game.game_hud(BADGER_SMASH_SURFACE_ID).is_some());
        assert!(game.game_hud(0xDEAD_BEEF).is_none());

        // Check surface renders court, goal zones, rails, net, players, and disc.
        let corner = game.sample(BADGER_SMASH_SURFACE_ID, 0, 0);
        let mut distinct = 0u32;
        for y in (0..SURFACE_HEIGHT).step_by(8) {
            for x in (0..SURFACE_WIDTH).step_by(8) {
                if game.sample(BADGER_SMASH_SURFACE_ID, x, y) != corner {
                    distinct += 1;
                }
            }
        }
        assert!(
            distinct > 100,
            "surface must render rich court, athletes, goal zones, and disc"
        );

        // Audio produces nonzero stereo PCM when unmuted and pure silence when muted.
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().any(|&[l, r]| l != 0 || r != 0));

        assert!(game.handle_input(AppInput::Char('m')));
        game.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));

        // Monotonic tick_effect advances simulation cleanly.
        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        assert_eq!(
            game.tick_effect(1_000 + u64::from(STEP_INTERVAL_MS)),
            TickEffect::MediaOnly
        );
    }
}
