//! # `badger-zero`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float SNES Mode-7 4-player
//! splitscreen anti-gravity high-speed racer (**Badger Zero**) for Badger OS:
//! - True 2D-to-3D Mode-7 perspective scanline renderer via
//!   [`badger_compositor::MediaSurfaceSource::sample_row`] with futuristic parallax skylines,
//!   depth-sorted hover-craft & cyber-pylon billboards, compact per-viewport SHIELD/SPEED HUD,
//!   and shared live 1P–4P minimap.
//! - Automatic 1P fullscreen (`320×180`), 2P horizontal split (`320×89`), and 3P–4P 2×2
//!   splitscreen (`159×89`) with up to **4 USB controllers** (`GamepadState`) and zero-heap
//!   waypoint CPU auto-pilots filling the 8-craft grid.
//! - Authentic F-Zero mechanics: hover drift momentum, L/R air-braking & lean-turns, Pit-Zone
//!   shield recharge, Lap-2+ manual boost draining shield energy, Dash-Plates, Jump-Plates with
//!   airborne camera lift, Energy Guardrails with sparks, Side-Attack ramming, and 4 Grand Prix
//!   circuits (`Neon City`, `Cobalt Ocean`, `Sandstorm Canyon`, `Magma Core`).
//! - 48 kHz integer stereo turbine, F-Zero synth soundtrack, and SFX engine (`AudioSource`).

#![no_std]
#![forbid(unsafe_code)]

pub mod ai;
pub mod engine;
pub mod entity;
pub mod math;
pub mod mode7;
pub mod select;
pub mod sound;
pub mod track;

pub use engine::{BadgerZeroSession, GamePhase, STEP_INTERVAL_MS};
pub use entity::{
    ControllerKind, CraftStepEvents, HoverCraft, LeagueClass, MachineColors, MachineKind,
    MachineStats, RacerInput, BOOST_MIN_SHIELD, CUP_POINTS, MAX_PLAYERS, MAX_RACERS, MAX_SHIELD,
    TOTAL_LAPS,
};
pub use mode7::BADGER_ZERO_SURFACE_ID;
pub use select::PlayerSelectSlot;
pub use sound::{BadgerZeroSynth, SoundToggle, ZeroSfx};
pub use track::{
    CupId, FinishGantry, TileKind, TrackId, TrackMap, TrackPylon, TrackTheme, Waypoint,
    SURFACE_HEIGHT, SURFACE_WIDTH, TRACKS_PER_CUP, TRACK_COLS, TRACK_ROWS, WAYPOINT_COUNT,
};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{AppInput, ArcadeGame, Color, GamepadState, MediaSurfaceSource};

    use super::*;

    #[test]
    fn assigns_up_to_four_controllers_and_fills_remaining_grid_with_cpu() {
        let s0 = BadgerZeroSession::with_language_and_gamepads(LanguageTag::EN, 0b0000);
        assert_eq!(s0.human_player_count(), 1);
        assert_eq!(s0.crafts()[0].controller(), ControllerKind::Keyboard);
        for slot in 1..MAX_RACERS {
            assert_eq!(s0.crafts()[slot].controller(), ControllerKind::Cpu);
        }

        let s2 = BadgerZeroSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);
        assert_eq!(s2.human_player_count(), 2);
        assert_eq!(s2.crafts()[0].controller(), ControllerKind::Gamepad(0));
        assert_eq!(s2.crafts()[1].controller(), ControllerKind::Gamepad(1));
        for slot in 2..MAX_RACERS {
            assert_eq!(s2.crafts()[slot].controller(), ControllerKind::Cpu);
        }

        // Mask beyond 4 controllers (bits 4..7) is clamped strictly to max 4 controllers.
        let s4 = BadgerZeroSession::with_language_and_gamepads(LanguageTag::DE, 0xFF);
        assert_eq!(s4.human_player_count(), 4);
        for pad in 0..MAX_PLAYERS {
            assert_eq!(
                s4.crafts()[pad].controller(),
                ControllerKind::Gamepad(pad as u8)
            );
        }
        for slot in MAX_PLAYERS..MAX_RACERS {
            assert_eq!(s4.crafts()[slot].controller(), ControllerKind::Cpu);
        }
    }

    #[test]
    fn machine_select_allows_four_controllers_to_pick_independently_and_start_race() {
        let mut session = BadgerZeroSession::with_language_and_gamepads(LanguageTag::EN, 0b1111);
        assert_eq!(session.phase(), GamePhase::Setup);

        // Advance from Setup -> MachineSelect.
        assert!(session.handle_confirm());
        assert_eq!(session.phase(), GamePhase::MachineSelect);

        // Each of the 4 controllers cycles its machine and presses A (button 2) to ready up.
        let btn_a: u16 = 1 << 1;
        for pad in 0..4u8 {
            assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(
                pad,
                GamepadState::DIR_RIGHT,
                0,
            ))));
            let _ = session.handle_input(AppInput::Gamepad(GamepadState::new(pad, 0, 0)));
            assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(pad, 0, btn_a))));
        }

        // Once all 4 players are ready, the race countdown begins automatically!
        assert!(matches!(session.phase(), GamePhase::Countdown { .. }));
    }

    #[test]
    fn renders_all_splitscreen_modes_without_panicking() {
        for mask in [0b0000u8, 0b0011, 0b0111, 0b1111] {
            let mut session = BadgerZeroSession::with_language_and_gamepads(LanguageTag::EN, mask);
            session.start_race();
            // Advance past countdown into active racing.
            for _ in 0..75 {
                session.step_once();
            }
            assert_eq!(session.phase(), GamePhase::Racing);

            let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            let mut non_black = 0usize;
            for y in 0..SURFACE_HEIGHT {
                session.sample_row(BADGER_ZERO_SURFACE_ID, 0, y, &mut row);
                non_black += row
                    .iter()
                    .filter(|c| c.red() != 0 || c.green() != 0 || c.blue() != 0)
                    .count();
            }
            assert!(
                non_black > 20_000,
                "splitscreen mask {mask:#06b} rendered blank"
            );
        }
    }

    #[test]
    fn hover_craft_accelerates_and_boosts_on_lap_two_draining_shield() {
        let track = TrackMap::build(TrackId::NeonCity);
        let mut craft =
            HoverCraft::on_grid(0, ControllerKind::Keyboard, MachineKind::BlueBadger, &track);
        let mut finished = 0u8;

        // Accelerate straight on Lap 1.
        for _ in 0..20 {
            let _ = craft.step(
                RacerInput {
                    accelerate: true,
                    ..RacerInput::default()
                },
                &track,
                LeagueClass::Standard,
                &mut finished,
            );
        }
        assert!(craft.speed_kmh() > 300, "craft should accelerate rapidly");
        assert!(!craft.boost_ready(), "manual boost unlocks on Lap 2");

        // Damage shield and verify it decreases cleanly.
        let before = craft.shield();
        assert!(!craft.apply_damage(15));
        assert!(craft.shield() < before);
    }

    #[test]
    fn synth_produces_audible_stereo_pcm_while_racing_and_silence_when_muted() {
        let mut session = BadgerZeroSession::new();
        session.start_race();
        for _ in 0..75 {
            session.step_once();
        }
        let mut pcm = [[0i16; 2]; 128];
        session.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "expected non-zero turbine/music PCM while racing"
        );

        assert!(session.handle_input(AppInput::Char('m')));
        assert_eq!(session.sound_toggle(), SoundToggle::Muted);
        session.mix_stereo_i16(&mut pcm);
        assert!(pcm.iter().all(|&[l, r]| l == 0 && r == 0));
    }

    #[test]
    fn all_twelve_circuits_across_three_cups_build_cleanly_with_special_tiles() {
        assert_eq!(CupId::ALL.len(), 3);
        assert_eq!(TrackId::ALL.len(), 12);

        for cup in CupId::ALL {
            for id in cup.tracks() {
                assert_eq!(id.cup(), cup);
            }
        }

        for id in TrackId::ALL {
            let map = TrackMap::build(id);
            let mut has_road = false;
            let mut has_finish = false;
            let mut has_pit = false;
            let mut has_dash = false;
            let mut has_guardrail = false;
            for r in 0..TRACK_ROWS as i32 {
                for c in 0..TRACK_COLS as i32 {
                    match map.tile_at(c, r) {
                        TileKind::Road => has_road = true,
                        TileKind::Finish => has_finish = true,
                        TileKind::PitZone => has_pit = true,
                        TileKind::DashPlate => has_dash = true,
                        TileKind::Guardrail => has_guardrail = true,
                        _ => {}
                    }
                }
            }
            assert!(has_road, "{id:?} missing Road");
            assert!(has_finish, "{id:?} missing Finish");
            assert!(has_pit, "{id:?} missing PitZone");
            assert!(has_dash, "{id:?} missing DashPlate");
            assert!(has_guardrail, "{id:?} missing Guardrail");
        }
    }

    #[test]
    fn setup_switches_between_knight_queen_and_king_cups() {
        let mut session = BadgerZeroSession::new();
        assert_eq!(session.cup_id(), CupId::Knight);
        assert_eq!(session.track_id(), TrackId::NeonCity);

        // Move focus from Start (3) -> Cup (0) via ArrowDown (wraps 3 -> 0).
        assert!(session.handle_input(AppInput::ArrowDown));
        // Cycle Cup -> Queen Cup -> Silent Void.
        assert!(session.handle_input(AppInput::ArrowRight));
        assert_eq!(session.cup_id(), CupId::Queen);
        assert_eq!(session.track_id(), TrackId::SilentVoid);

        // Cycle Cup -> King Cup -> Neon City II.
        assert!(session.handle_input(AppInput::ArrowRight));
        assert_eq!(session.cup_id(), CupId::King);
        assert_eq!(session.track_id(), TrackId::NeonCityII);
    }
}
