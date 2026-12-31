mod common;

use badger_abi::{AudioSource, AudioVolume};
use badger_compositor::Color;
use badger_console::{
    ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, ConsoleStatusBar, GameId, MenuAction,
    RenderDirty, UsbLinkSpeed, UsbPollDiag,
};

use common::{
    pad_button, render_checksum, tap, PAD_BACK, PAD_CONFIRM, PAD_DOWN, PAD_LEFT, PAD_RIGHT,
    PAD_SELECT, PAD_START,
};

#[test]
fn menu_actions_expose_english_labels_and_mode_specific_lists() {
    assert_eq!(MenuAction::Sound.label(), "SOUND");
    assert_eq!(MenuAction::Controls.label(), "CONTROLS");
    assert_eq!(MenuAction::About.label(), "ABOUT");
    assert_eq!(MenuAction::Screensaver.label(), "SCREENSAVER");
    assert_eq!(MenuAction::ExitGame.label(), "EXIT GAME");
    assert_eq!(MenuAction::PowerOff.label(), "POWER OFF");

    let mut session = ConsoleSession::new();
    assert_eq!(
        session.menu_actions(),
        &[
            MenuAction::Sound,
            MenuAction::Controls,
            MenuAction::About,
            MenuAction::Screensaver,
            MenuAction::PowerOff,
        ]
    );

    session.launch_selected();
    assert_eq!(
        session.menu_actions(),
        &[
            MenuAction::Sound,
            MenuAction::Controls,
            MenuAction::About,
            MenuAction::Screensaver,
            MenuAction::ExitGame,
        ]
    );
}

#[test]
fn select_opens_launcher_menu_ignores_unrelated_buttons_and_back_closes_it() {
    let mut session = ConsoleSession::new();
    let (launcher_plain, _) = render_checksum(&session, 640, 360);

    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_SELECT)));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(session.is_menu_open());
    let (launcher_menu_0, bg_menu) = render_checksum(&session, 640, 360);
    assert_eq!(bg_menu, Color::rgb(0, 0, 0));
    assert_ne!(launcher_plain, launcher_menu_0);

    for ignored in [PAD_SELECT, pad_button(1), pad_button(4), PAD_START] {
        assert!(!tap(&mut session, ignored));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    }

    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
}

#[test]
fn controls_modal_opens_from_menu_and_only_back_returns_to_menu() {
    let mut session = ConsoleSession::new();
    assert!(tap(&mut session, PAD_SELECT));
    let (menu_0, _) = render_checksum(&session, 640, 360);

    assert!(tap(&mut session, PAD_DOWN));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
    let (menu_1, _) = render_checksum(&session, 640, 360);
    assert_ne!(menu_0, menu_1);

    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: true,
        }
    );
    assert!(session.is_help_open());

    for ignored in [
        PAD_SELECT,
        pad_button(1),
        PAD_CONFIRM,
        pad_button(4),
        PAD_START,
    ] {
        assert!(!tap(&mut session, ignored));
        assert_eq!(
            session.modal(),
            ConsoleModal::Controls {
                return_to_menu: true,
            }
        );
    }

    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
}

#[test]
fn about_modal_opens_from_menu_and_only_back_returns_to_menu() {
    let mut session = ConsoleSession::new();
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_DOWN));
    assert!(tap(&mut session, PAD_DOWN));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });

    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::About);
    assert!(session.is_about_open());

    for ignored in [
        PAD_SELECT,
        pad_button(1),
        PAD_CONFIRM,
        pad_button(4),
        PAD_START,
    ] {
        assert!(!tap(&mut session, ignored));
        assert_eq!(session.modal(), ConsoleModal::About);
    }

    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });
}

#[test]
fn power_off_menu_action_sets_one_shot_power_off_request() {
    let mut session = ConsoleSession::new();
    assert!(!session.take_power_off_request());

    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..4 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 4 });

    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert!(session.take_power_off_request());
    assert!(!session.take_power_off_request());
}

#[test]
fn in_game_select_opens_game_controls_and_second_select_opens_game_menu() {
    let mut session = ConsoleSession::new();
    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    let (play_plain, _) = render_checksum(&session, 640, 360);
    assert!(tap(&mut session, PAD_SELECT));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: false,
        }
    );
    assert!(session.is_help_open());
    assert!(!session.is_menu_open());
    assert!(
        !session.tick(1_000),
        "gameplay simulation must freeze while Controller Guide modal is open"
    );
    let (play_controls, play_bg) = render_checksum(&session, 640, 360);
    assert_eq!(play_bg, Color::rgb(0, 0, 0));
    assert_ne!(play_plain, play_controls);

    // Back closes Controller Guide and resumes gameplay.
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    // Select opens Controller Guide; a second Select opens GAME MENU; EXIT GAME returns to Launcher.
    assert!(tap(&mut session, PAD_SELECT));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: false,
        }
    );
    assert!(tap(&mut session, PAD_SELECT));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(
        !session.tick(2_000),
        "gameplay simulation must freeze while Game Menu modal is open"
    );
    for _ in 0..4 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 4 });
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.modal(), ConsoleModal::None);
}

#[test]
fn in_game_select_opens_controls_in_every_game() {
    for (idx, &game) in GameId::ALL.iter().enumerate() {
        let mut session = ConsoleSession::new();
        let _ = session.select_index(idx);
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(game));

        let (plain_crc, _) = render_checksum(&session, 640, 360);
        assert!(tap(&mut session, PAD_SELECT));
        assert_eq!(
            session.modal(),
            ConsoleModal::Controls {
                return_to_menu: false,
            },
            "Select in {game:?} must open the game-specific Controller Guide instead of GAME MENU"
        );
        let (controls_crc, _) = render_checksum(&session, 640, 360);
        assert_ne!(plain_crc, controls_crc);

        assert!(tap(&mut session, PAD_BACK));
        assert_eq!(session.modal(), ConsoleModal::None);
    }
}

#[test]
fn l1_button_is_unmapped_and_uart_toggle_help_still_works() {
    let mut session = ConsoleSession::new();
    let l1 = pad_button(5);

    assert!(!session.is_help_open());
    assert!(!tap(&mut session, l1));
    assert_eq!(session.modal(), ConsoleModal::None);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    assert!(!tap(&mut session, l1));
    assert_eq!(session.modal(), ConsoleModal::None);

    let (play_plain, _) = render_checksum(&session, 640, 360);
    assert!(session.handle_input(ConsoleInput::ToggleHelp));
    assert!(session.is_help_open());
    assert!(
        !session.tick(1_000),
        "gameplay simulation must freeze while Controller Help modal is open"
    );
    let (play_help, play_help_bg) = render_checksum(&session, 640, 360);
    assert_eq!(play_help_bg, Color::rgb(0, 0, 0));
    assert_ne!(play_plain, play_help);

    assert!(session.handle_input(ConsoleInput::MenuBack));
    assert!(!session.is_help_open());
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
}

#[test]
fn about_modal_renders_build_version_and_live_usb_diagnostics() {
    let mut session = ConsoleSession::new();
    session.set_build_version("V0.1.0-TEST123");
    let _ = session.take_dirty();
    let (launcher_before, _) = render_checksum(&session, 640, 360);

    let diag = UsbPollDiag::new(
        1,
        UsbLinkSpeed::Low,
        12,
        4,
        0,
        0,
        [0x7F, 0x7F, 0x86, 0x7F, 0x7F, 0x0F, 0x00, 0xC0],
        8,
    );
    session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 5, None));
    assert!(!session.take_dirty());
    let (launcher_after, _) = render_checksum(&session, 640, 360);
    assert_eq!(launcher_before, launcher_after);

    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    for _ in 0..2 {
        assert!(session.handle_input(ConsoleInput::Down));
    }
    assert!(session.handle_input(ConsoleInput::Confirm));
    assert_eq!(session.modal(), ConsoleModal::About);
    let _ = session.take_dirty();
    let (about_base_hash, _) = render_checksum(&session, 640, 360);

    session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 6, Some(diag)));
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (about_diag_hash, bg) = render_checksum(&session, 640, 360);
    assert_eq!(bg, Color::rgb(0, 0, 0));
    assert_ne!(
        about_base_hash, about_diag_hash,
        "live uptime and USB telemetry must visibly update the ABOUT modal"
    );

    session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 6, Some(diag)));
    assert!(!session.take_dirty());
}

#[test]
fn sound_menu_button_adjusts_volume_via_dpad_and_scales_audio_output() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.audio_volume(), AudioVolume::DEFAULT);

    assert!(tap(&mut session, PAD_SELECT));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    let (crc_75, _) = render_checksum(&session, 640, 360);

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.audio_volume().percent(), 65);
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    let (crc_65, _) = render_checksum(&session, 640, 360);
    assert_ne!(crc_75, crc_65);

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.audio_volume().percent(), 75);

    for _ in 0..8 {
        let _ = tap(&mut session, PAD_LEFT);
    }
    assert_eq!(session.audio_volume().percent(), 0);
    assert!(session.audio_volume().is_silent());
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.audio_volume().percent(), 0);

    session.launch_selected();
    let mut buf = [[0i16; 2]; 128];
    session.mix_stereo_i16(&mut buf);
    assert!(buf.iter().all(|f| *f == [0, 0]));

    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    assert!(session.handle_input(ConsoleInput::Right));
    assert!(session.handle_input(ConsoleInput::Right));
    assert_eq!(session.audio_volume().percent(), 20);
    assert!(session.handle_input(ConsoleInput::Confirm));
    assert_eq!(session.modal(), ConsoleModal::None);
    session.mix_stereo_i16(&mut buf);
    assert!(buf.iter().any(|f| f[0] != 0 || f[1] != 0));
}
