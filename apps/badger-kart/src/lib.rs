//! # `badger-kart`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap SNES Mode-7 4-player splitscreen kart
//! racer (**Badger Kart**) for Badger OS:
//! - True 2D-to-3D Mode-7 perspective scanline floor renderer via
//!   [`badger_compositor::MediaSurfaceSource::sample_row`] with parallax horizon, depth-sorted
//!   billboard sprites, and live shared 1P–4P minimap.
//! - Automatic 1P fullscreen, 2P horizontal split, and 3–4P 2×2 splitscreen with up to 4 USB
//!   controllers (`GamepadState`) and zero-heap waypoint CPU drivers.
//! - SNES-style hop & drift with Mini-Turbo boost, 4 Grand Prix circuits (`Badger Circuit`,
//!   `Dune Drift`, `Frost Lake`, `Starlight Raceway`), 8 Super Mario Kart-inspired Item Box
//!   power-ups (`Turbo Berry`, `Banana`, `Badger Shell`, `Red Shell`, `Super Star`, `Lightning`,
//!   `Feather`, `Ghost`), and 48 kHz integer stereo engine + racing synth (`AudioSource`).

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
pub mod ui;

pub use engine::{
    BadgerKartSession, GamePhase, ACTION_CLASS_NEXT, ACTION_NEXT_RACE, ACTION_RESET_CUP,
    ACTION_SHOW_CONTROLS, ACTION_SHOW_ITEMS, ACTION_START_PAUSE, ACTION_TOGGLE_MUTE,
    ACTION_TRACK_NEXT, STEP_INTERVAL_MS,
};
pub use entity::{
    racer_outfit, ControllerKind, Hazard, HazardKind, ItemKind, Kart, KartInput, KartVariant,
    RaceClass, RacerCharacter, RacerLoadout, RacerStats, CUP_POINTS, MAX_HAZARDS, MAX_PLAYERS,
    MAX_RACERS, TOTAL_LAPS,
};
pub use mode7::BADGER_KART_SURFACE_ID;
pub use select::{PlayerSelectSlot, SelectRow};
pub use sound::{BadgerKartSynth, KartSfx, SoundToggle};
pub use track::{
    FinishGantry, ItemBoxSpawn, SceneryProp, SpectatorStand, TileKind, TrackId, TrackMap,
    TrackTheme, Waypoint, MAX_ITEM_BOXES, MAX_SPECTATORS, SURFACE_HEIGHT, SURFACE_WIDTH,
    TRACK_COLS, TRACK_ROWS, WAYPOINT_COUNT,
};
pub use ui::{BadgerKartStrings, BadgerKartUi, CONTROLS_GUIDE_ENTRIES, ITEM_GUIDE_ENTRIES};

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{
        AppInput, ArcadeGame, Color, GameHudLayout, GamepadState, MediaSurfaceSource, Rect,
    };

    use super::*;

    #[test]
    fn assigns_up_to_four_gamepads_and_fills_remaining_slots_with_cpu() {
        let s0 = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b0000);
        assert_eq!(s0.karts().len(), MAX_RACERS);
        assert_eq!(s0.karts()[0].controller(), ControllerKind::Keyboard);
        for slot in 1..MAX_RACERS {
            assert_eq!(s0.karts()[slot].controller(), ControllerKind::Cpu);
        }
        assert_eq!(s0.human_player_count(), 1);

        let s2 = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b0011);
        assert_eq!(s2.karts()[0].controller(), ControllerKind::Gamepad(0));
        assert_eq!(s2.karts()[1].controller(), ControllerKind::Gamepad(1));
        for slot in 2..MAX_RACERS {
            assert_eq!(s2.karts()[slot].controller(), ControllerKind::Cpu);
        }
        assert_eq!(s2.human_player_count(), 2);

        let s4 = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b1111);
        assert_eq!(s4.human_player_count(), 4);
        for pad in 0..MAX_PLAYERS {
            assert_eq!(
                s4.karts()[pad].controller(),
                ControllerKind::Gamepad(pad as u8)
            );
        }
        for slot in MAX_PLAYERS..MAX_RACERS {
            assert_eq!(s4.karts()[slot].controller(), ControllerKind::Cpu);
        }
    }

    #[test]
    fn every_track_has_drivable_start_grid_item_boxes_and_scenery() {
        for id in TrackId::ALL {
            let map = TrackMap::generate(id);
            assert!(!map.item_boxes().is_empty(), "{id:?} must have item boxes");
            assert!(!map.props().is_empty(), "{id:?} must have trackside props");
            assert_eq!(
                map.spectators().len(),
                MAX_SPECTATORS,
                "{id:?} must place all {MAX_SPECTATORS} cheering spectator clusters on offroad"
            );
            let gantry = map.finish_gantry();
            assert_ne!(
                (gantry.left_x, gantry.left_y),
                (gantry.right_x, gantry.right_y),
                "{id:?} finish gantry must span across the track"
            );
            for stand in map.spectators() {
                assert_eq!(
                    map.tile_at_texel(stand.x, stand.y),
                    TileKind::Offroad,
                    "{id:?} spectator stand must sit strictly on offroad"
                );
            }
            for slot in 0..MAX_RACERS {
                let (x_q8, y_q8, _) = map.start_grid_pose(slot);
                let tile = map.tile_at_texel(x_q8 >> math::POS_SHIFT, y_q8 >> math::POS_SHIFT);
                assert!(
                    tile.is_road(),
                    "{id:?} slot {slot} must start on drivable road, got {tile:?}"
                );
            }
        }
    }

    #[test]
    fn kart_accelerates_drifts_and_triggers_mini_turbo() {
        const L1_MASK: u16 = 1 << 4;
        const R2_MASK: u16 = 1 << 7;

        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        session.start_racing_now();

        // Accelerate straight with Pad 0 R2.
        let gas = GamepadState::new(0, 0, R2_MASK);
        session.handle_input(AppInput::Gamepad(gas));
        for i in 0..25u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert!(
            session.karts()[0].speed_q8() > 350,
            "kart should accelerate"
        );

        // Hop + steer right + hold drift (R2 + L1 + Right) for 24 ticks to charge Mini-Turbo.
        let drift_right = GamepadState::new(0, GamepadState::DIR_RIGHT, R2_MASK | L1_MASK);
        session.handle_input(AppInput::Gamepad(drift_right));
        for i in 25..50u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert!(
            session.karts()[0].drift_charge() >= 18,
            "drift should charge"
        );

        // Release drift -> triggers Mini-Turbo boost!
        session.handle_input(AppInput::Gamepad(gas));
        session.tick_effect(50 * STEP_INTERVAL_MS);
        assert!(
            session.karts()[0].boost_ticks() > 0,
            "releasing charged drift must grant mini-turbo boost"
        );
    }

    #[test]
    fn only_r2_accelerates_l2_brakes_and_face_buttons_1_to_4_are_unmapped_while_racing() {
        const B1_TO_B4_MASK: u16 = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3);
        const L2_MASK: u16 = 1 << 6;
        const R2_MASK: u16 = 1 << 7;

        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0b0001);
        session.start_racing_now();

        // Buttons 1..4 and D-Pad Up must NOT accelerate or hop/drift on gamepad.
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_UP,
            B1_TO_B4_MASK,
        )));
        for i in 0..25u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert_eq!(
            session.karts()[0].speed_q8(),
            0,
            "B1..B4 and D-Pad Up must not accelerate kart"
        );

        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, R2_MASK)));
        for i in 25..50u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        let speed_after_gas = session.karts()[0].speed_q8();
        assert!(
            speed_after_gas > 350,
            "R2 trigger must accelerate kart, got {speed_after_gas}"
        );

        // Holding B1..B4 while steering at speed must NOT trigger a drift or brake.
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            R2_MASK | B1_TO_B4_MASK,
        )));
        for i in 50..60u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert_eq!(
            session.karts()[0].drifting(),
            0,
            "B1..B4 must not trigger drift while racing"
        );
        assert!(
            session.karts()[0].speed_q8() >= speed_after_gas,
            "B1..B4 must not brake while racing"
        );

        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, L2_MASK)));
        for i in 60..75u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        let speed_after_brake = session.karts()[0].speed_q8();
        assert!(
            speed_after_brake < speed_after_gas / 2,
            "L2 trigger must brake kart (before={speed_after_gas}, after={speed_after_brake})"
        );
    }

    #[test]
    fn mode7_sample_row_renders_sky_and_perspective_floor_in_1p_and_4p_splitscreen() {
        for mask in [0b0000u8, 0b0011, 0b1111] {
            let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, mask);
            session.start_racing_now();
            session.tick_effect(0);
            session.tick_effect(STEP_INTERVAL_MS * 3);

            let mut top_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            let mut floor_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            session.sample_row(BADGER_KART_SURFACE_ID, 0, 8, &mut top_row);
            session.sample_row(BADGER_KART_SURFACE_ID, 0, 80, &mut floor_row);

            assert_ne!(
                top_row[10], floor_row[10],
                "sky and Mode-7 floor must differ"
            );
            // In 4-player splitscreen, the center vertical divider column must be drawn
            // (checked in the upper sky row above the centered 4P minimap).
            if mask == 0b1111 {
                assert_eq!(top_row[159], Color::rgb(18, 22, 36));
            }
        }
    }

    #[test]
    fn synth_emits_nonzero_pcm_during_active_race() {
        let mut session = BadgerKartSession::new();
        session.start_racing_now();
        session.tick_effect(0);
        session.tick_effect(STEP_INTERVAL_MS * 2);

        let mut pcm = [[0i16; 2]; 256];
        session.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "engine + racing synth must emit audible PCM"
        );
    }

    #[test]
    fn setup_menu_only_starts_race_when_start_button_is_clicked() {
        const B1_MASK: u16 = 1 << 0;
        const B3_MASK: u16 = 1 << 2;
        const B10_MASK: u16 = 1 << 9;

        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert_eq!(session.phase(), GamePhase::Setup);
        assert_eq!(session.setup_focus(), 0);

        // On TRACK (row 0), B1, B3, B10, Enter, and Space must NOT start the race.
        assert!(!session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B1_MASK))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(!session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(!session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B10_MASK))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(!session.handle_input(AppInput::Enter));
        assert!(!session.handle_input(AppInput::Char(' ')));
        assert_eq!(session.phase(), GamePhase::Setup);

        // On CLASS (row 1), B3 and Enter must NOT start the race either.
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 1);
        assert!(!session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(!session.handle_input(AppInput::Enter));
        assert_eq!(session.phase(), GamePhase::Setup);

        // Navigate to START button (row 4): CLASS (1) -> ITEMS (2) -> CONTROLS (3) -> START (4).
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 2);
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 3);
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 4);

        // Pressing B3 on START opens per-player Character & Kart Select.
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        assert_eq!(session.phase(), GamePhase::CharacterSelect);
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        // Pressing B10 (Start) locks in P1 READY -> begins the race countdown.
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B10_MASK))));
        assert!(matches!(session.phase(), GamePhase::Countdown { .. }));

        // Keyboard Enter on START also opens Character Select, then confirming READY starts race.
        let mut kb = BadgerKartSession::with_language_and_gamepads(LanguageTag::EN, 0);
        assert!(kb.handle_input(AppInput::ArrowUp)); // wraps from 0 -> 4 (START)
        assert_eq!(kb.setup_focus(), 4);
        assert!(kb.handle_input(AppInput::Enter));
        assert_eq!(kb.phase(), GamePhase::CharacterSelect);
        assert!(kb.handle_input(AppInput::Enter)); // Character -> Kart
        assert!(kb.handle_input(AppInput::Enter)); // Kart -> Ready
        assert!(kb.handle_input(AppInput::Enter)); // Ready -> Countdown
        assert!(matches!(kb.phase(), GamePhase::Countdown { .. }));

        let de = BadgerKartStrings::for_language(LanguageTag::DE);
        let en = BadgerKartStrings::for_language(LanguageTag::EN);
        assert!(de.setup_hint.contains("B3"));
        assert!(en.setup_hint.contains("B3"));
        assert!(de.new_cup_hint.contains("B3"));
        assert!(en.new_cup_hint.contains("B3"));
    }

    #[test]
    fn hud_omits_sidebar_and_fills_full_widescreen_viewport() {
        let session = BadgerKartSession::new();
        let hud = session
            .game_hud(BADGER_KART_SURFACE_ID)
            .expect("Badger Kart must publish a GameHud");
        assert!(
            hud.standings().is_none(),
            "Badger Kart must not reserve a right-hand standings sidebar"
        );
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            let screen = Rect::new(0, 0, w, h);
            let layout =
                GameHudLayout::compute_for_hud(screen, SURFACE_WIDTH, SURFACE_HEIGHT, &hud);
            assert_eq!(layout.play_rect(), screen);
            assert_eq!(layout.frame_rect(), screen);
        }
    }

    #[test]
    fn setup_menu_items_button_opens_english_item_descriptions_and_returns() {
        use badger_compositor::HudOverlay;

        const B2_MASK: u16 = 1 << 1;
        const B3_MASK: u16 = 1 << 2;

        // Verify even in German UI mode, the Items modal lists all items in English.
        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert_eq!(session.phase(), GamePhase::Setup);
        assert_eq!(session.setup_focus(), 0);

        let setup_hud = session
            .game_hud(BADGER_KART_SURFACE_ID)
            .expect("setup hud must be present");
        let Some(HudOverlay::MatchSetup(setup)) = setup_hud.overlay() else {
            panic!("expected MatchSetup overlay in Setup phase");
        };
        let buttons = setup.action_buttons();
        assert_eq!(buttons.len(), 3);
        assert_eq!(buttons[0].as_str(), "ITEMS");
        assert_eq!(buttons[1].as_str(), "CONTROLS");
        assert_eq!(buttons[2].as_str(), "START");

        // Navigate down twice: TRACK (0) -> CLASS (1) -> ITEMS (2).
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 1);
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 2);

        // Press B3 on ITEMS button -> opens GamePhase::Items.
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        assert_eq!(session.phase(), GamePhase::Items);

        let items_hud = session
            .game_hud(BADGER_KART_SURFACE_ID)
            .expect("items hud must be present");
        let Some(HudOverlay::InfoList(list)) = items_hud.overlay() else {
            panic!("expected InfoList overlay in Items phase");
        };
        assert_eq!(list.title(), "ITEMS");
        assert_eq!(list.entries().len(), 8);
        assert_eq!(list.entries()[0].name(), "TURBO BERRY");
        assert!(list.entries()[0].description().contains("boost"));
        assert_eq!(list.entries()[1].name(), "BANANA");
        assert!(list.entries()[1].description().contains("spin out"));
        assert_eq!(list.entries()[2].name(), "BADGER SHELL");
        assert!(list.entries()[2].description().contains("bounces"));
        assert_eq!(list.entries()[3].name(), "RED SHELL");
        assert!(list.entries()[3].description().contains("Homing"));
        assert_eq!(list.entries()[4].name(), "SUPER STAR");
        assert!(list.entries()[4].description().contains("Invincible"));
        assert_eq!(list.entries()[5].name(), "LIGHTNING");
        assert!(list.entries()[5].description().contains("shrinks"));
        assert_eq!(list.entries()[6].name(), "FEATHER");
        assert!(list.entries()[6].description().contains("leap"));
        assert_eq!(list.entries()[7].name(), "GHOST");
        assert!(list.entries()[7].description().contains("steal"));

        // Release and press B2 -> returns to Setup with focus preserved on ITEMS.
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B2_MASK))));
        assert_eq!(session.phase(), GamePhase::Setup);
        assert_eq!(session.setup_focus(), 2);

        // Keyboard Enter on ITEMS opens it, Escape closes it, and Desktop Action toggles it.
        assert!(session.handle_input(AppInput::Enter));
        assert_eq!(session.phase(), GamePhase::Items);
        assert!(session.handle_input(AppInput::Escape));
        assert_eq!(session.phase(), GamePhase::Setup);
        assert!(session.handle_input(AppInput::Action(ACTION_SHOW_ITEMS)));
        assert_eq!(session.phase(), GamePhase::Items);
        assert!(session.handle_input(AppInput::Action(ACTION_SHOW_ITEMS)));
        assert_eq!(session.phase(), GamePhase::Setup);
    }

    #[test]
    fn setup_menu_controls_button_opens_controls_guide_and_returns() {
        use badger_compositor::HudOverlay;

        const B2_MASK: u16 = 1 << 1;
        const B3_MASK: u16 = 1 << 2;

        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        assert_eq!(session.phase(), GamePhase::Setup);

        // Navigate down three times: TRACK (0) -> CLASS (1) -> ITEMS (2) -> CONTROLS (3).
        assert!(session.handle_input(AppInput::ArrowDown));
        assert!(session.handle_input(AppInput::ArrowDown));
        assert!(session.handle_input(AppInput::ArrowDown));
        assert_eq!(session.setup_focus(), 3);

        // Press B3 on CONTROLS button -> opens GamePhase::Controls.
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B3_MASK))));
        assert_eq!(session.phase(), GamePhase::Controls);

        let controls_hud = session
            .game_hud(BADGER_KART_SURFACE_ID)
            .expect("controls hud must be present");
        let Some(HudOverlay::InfoList(list)) = controls_hud.overlay() else {
            panic!("expected InfoList overlay in Controls phase");
        };
        assert_eq!(list.title(), "CONTROLS");
        assert_eq!(list.entries().len(), CONTROLS_GUIDE_ENTRIES.len());
        assert_eq!(list.entries()[0].name(), "STEER");
        assert_eq!(list.entries()[1].name(), "ACCELERATE");
        assert!(list.entries()[1].description().contains("R2"));
        assert_eq!(list.entries()[2].name(), "BRAKE / REVERSE");
        assert!(list.entries()[2].description().contains("L2"));
        assert!(!list.entries()[2].description().contains("B4"));
        assert_eq!(list.entries()[3].name(), "HOP & DRIFT");
        assert!(list.entries()[3].description().contains("L1"));
        assert!(!list.entries()[3].description().contains("B2"));
        assert_eq!(list.entries()[4].name(), "USE ITEM");
        assert!(list.entries()[4].description().contains("R1"));
        assert!(!list.entries()[4].description().contains("B3"));

        // Release and press B2 -> returns to Setup with focus preserved on CONTROLS (3).
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B2_MASK))));
        assert_eq!(session.phase(), GamePhase::Setup);
        assert_eq!(session.setup_focus(), 3);

        // Keyboard Enter on CONTROLS opens it, Escape closes it, and Desktop Action toggles it.
        assert!(session.handle_input(AppInput::Enter));
        assert_eq!(session.phase(), GamePhase::Controls);
        assert!(session.handle_input(AppInput::Escape));
        assert_eq!(session.phase(), GamePhase::Setup);
        assert!(session.handle_input(AppInput::Action(ACTION_SHOW_CONTROLS)));
        assert_eq!(session.phase(), GamePhase::Controls);
        assert!(session.handle_input(AppInput::Action(ACTION_SHOW_CONTROLS)));
        assert_eq!(session.phase(), GamePhase::Setup);
    }

    #[test]
    fn wrong_way_flag_triggers_when_turning_around_or_reversing_and_clears_forward() {
        const L2_MASK: u16 = 1 << 6;
        const R2_MASK: u16 = 1 << 7;

        // Forward driving from start grid must never trigger wrong-way on any circuit.
        for track_id in TrackId::ALL {
            let mut session =
                BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
            session.select_track(track_id);
            session.start_racing_now();
            session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, R2_MASK)));
            for i in 0..25u64 {
                session.tick_effect(i * STEP_INTERVAL_MS);
            }
            assert!(
                !session.karts()[0].is_wrong_way(),
                "driving forward on {track_id:?} must not trigger wrong-way flag"
            );
        }

        // Reversing against the circuit triggers wrong-way; accelerating forward clears it.
        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0001);
        session.start_racing_now();
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, L2_MASK)));
        for i in 0..20u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert!(
            session.karts()[0].is_wrong_way(),
            "reversing against track direction must trigger wrong-way flag"
        );

        // Accelerate forward -> wrong-way warning clears.
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, R2_MASK)));
        for i in 20..40u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert!(
            !session.karts()[0].is_wrong_way(),
            "driving forward again must clear wrong-way flag"
        );

        // U-turn 180 degrees and drive forward against the track -> triggers wrong-way marshal.
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            R2_MASK,
        )));
        for i in 40..105u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, R2_MASK)));
        for i in 105..125u64 {
            session.tick_effect(i * STEP_INTERVAL_MS);
        }
        assert!(
            session.karts()[0].is_wrong_way(),
            "driving 180 degrees against track direction must trigger wrong-way flag"
        );

        // Verify the waving marshal renders in 1P fullscreen upper-center sky.
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let flag_red = Color::rgb(236, 40, 46);
        let mut found_marshal = false;
        for y in 14..58u32 {
            session.sample_row(BADGER_KART_SURFACE_ID, 0, y, &mut row);
            if row[136..184].contains(&flag_red) {
                found_marshal = true;
                break;
            }
        }
        assert!(
            found_marshal,
            "flag-waving marshal must be rendered in 1P sky when driving the wrong way"
        );
    }

    #[test]
    fn each_player_picks_character_and_vehicle_in_own_area_before_race_starts() {
        const B2_MASK: u16 = 1 << 1;
        const B3_MASK: u16 = 1 << 2;
        const B10_MASK: u16 = 1 << 9;

        // 2-player session (Pad 0 = P1, Pad 1 = P2, Slots 2..3 = CPU).
        let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, 0b0011);
        session.enter_character_select();
        assert_eq!(session.phase(), GamePhase::CharacterSelect);
        assert!(!session.select_slots()[0].is_ready());
        assert!(!session.select_slots()[1].is_ready());
        assert!(session.select_slots()[2].is_ready());
        assert!(session.select_slots()[3].is_ready());
        assert!(!session.all_players_ready());

        // P1 cycles character right (Blitz -> Frost -> Bramble), moves to Kart, cycles right (ClassicPipe -> AeroBolt).
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_DOWN,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert_eq!(
            session.select_slots()[0].loadout(),
            RacerLoadout::new(RacerCharacter::Bramble, KartVariant::AeroBolt)
        );
        // P2 must remain completely unaffected by P1's inputs.
        assert_eq!(
            session.select_slots()[1].loadout(),
            RacerLoadout::default_for_slot(1)
        );

        // P1 locks in READY -> race MUST NOT start while P2 is still choosing!
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B10_MASK)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(session.select_slots()[0].is_ready());
        assert_eq!(
            session.phase(),
            GamePhase::CharacterSelect,
            "race must wait until all human players are ready"
        );
        // While ready, P1 cannot accidentally change loadout with Left/Right.
        assert!(!session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_LEFT,
            0
        ))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert_eq!(
            session.select_slots()[0].loadout(),
            RacerLoadout::new(RacerCharacter::Bramble, KartVariant::AeroBolt)
        );

        // P1 can un-ready with B2, switch to Tank, and re-ready.
        assert!(session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B2_MASK))));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(!session.select_slots()[0].is_ready());
        assert_eq!(session.phase(), GamePhase::CharacterSelect);
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_UP,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_UP,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            0,
            GamepadState::DIR_RIGHT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert_eq!(
            session.select_slots()[0].loadout(),
            RacerLoadout::new(RacerCharacter::Tank, KartVariant::AeroBolt)
        );
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, B10_MASK)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(0, 0, 0)));
        assert!(session.select_slots()[0].is_ready());
        assert_eq!(session.phase(), GamePhase::CharacterSelect);

        // Now P2 picks Blitz + IronBadger and confirms through B3 (Character -> Kart -> Ready -> Lock).
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, B3_MASK)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 0)));
        session.handle_input(AppInput::Gamepad(GamepadState::new(
            1,
            GamepadState::DIR_LEFT,
            0,
        )));
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 0)));
        assert_eq!(
            session.select_slots()[1].loadout(),
            RacerLoadout::new(RacerCharacter::Blitz, KartVariant::IronBadger)
        );
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, B3_MASK))); // Kart -> Ready
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, 0)));
        assert_eq!(session.phase(), GamePhase::CharacterSelect);
        session.handle_input(AppInput::Gamepad(GamepadState::new(1, 0, B3_MASK))); // Ready -> Countdown!

        assert!(
            matches!(session.phase(), GamePhase::Countdown { .. }),
            "race must start once all human players are ready"
        );
        assert_eq!(
            session.karts()[0].loadout(),
            RacerLoadout::new(RacerCharacter::Tank, KartVariant::AeroBolt)
        );
        assert_eq!(
            session.karts()[1].loadout(),
            RacerLoadout::new(RacerCharacter::Blitz, KartVariant::IronBadger)
        );
    }

    #[test]
    fn character_select_screen_renders_for_1p_2p_and_4p_without_blocking_overlay() {
        for mask in [0b0000u8, 0b0011, 0b1111] {
            let mut session = BadgerKartSession::with_language_and_gamepads(LanguageTag::DE, mask);
            session.enter_character_select();
            let hud = session
                .game_hud(BADGER_KART_SURFACE_ID)
                .expect("hud must exist");
            assert!(
                hud.overlay().is_none(),
                "CharacterSelect renders directly on the 320x180 surface without a modal overlay"
            );
            let mut header_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            let mut panel_row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
            session.sample_row(BADGER_KART_SURFACE_ID, 0, 6, &mut header_row);
            session.sample_row(BADGER_KART_SURFACE_ID, 0, 48, &mut panel_row);
            assert!(
                header_row.iter().any(|&c| c == Color::rgb(242, 246, 252)),
                "title text must be rendered in header for mask {mask:#b}"
            );
            assert!(
                panel_row.iter().any(|&c| c != Color::rgb(18, 27, 43)),
                "player selection panels must be rendered for mask {mask:#b}"
            );
        }
    }
}
