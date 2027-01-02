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
fn select_opens_launcher_menu_ignores_other_buttons_and_only_back_closes_it() {
    let mut session = ConsoleSession::new();
    let (launcher_plain, _) = render_checksum(&session, 640, 360);

    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_SELECT)));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(session.is_menu_open());
    let (launcher_menu_0, bg_menu) = render_checksum(&session, 640, 360);
    assert_eq!(bg_menu, Color::rgb(0, 0, 0));
    assert_ne!(launcher_plain, launcher_menu_0);

    // Pressing Select again or any unrelated button must NOT close the menu.
    for ignored in [pad_button(1), pad_button(4), PAD_SELECT, PAD_START] {
        assert!(!tap(&mut session, ignored));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    }

    // Only Button 2 (Back) closes the menu.
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
}

#[test]
fn controls_modal_opens_from_menu_ignores_select_and_only_back_returns_to_menu() {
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
        pad_button(1),
        PAD_CONFIRM,
        pad_button(4),
        PAD_SELECT,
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

    // Only Button 2 (Back) returns to the menu, and Button 2 again closes the menu.
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
}

#[test]
fn about_modal_opens_from_menu_ignores_select_and_only_back_returns_to_menu() {
    let mut session = ConsoleSession::new();
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_DOWN));
    assert!(tap(&mut session, PAD_DOWN));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });

    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::About);
    assert!(session.is_about_open());

    for ignored in [
        pad_button(1),
        PAD_CONFIRM,
        pad_button(4),
        PAD_SELECT,
        PAD_START,
    ] {
        assert!(!tap(&mut session, ignored));
        assert_eq!(session.modal(), ConsoleModal::About);
    }

    // Only Button 2 (Back) returns to the menu, and Button 2 again closes the menu.
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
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
fn in_game_select_opens_game_menu_and_only_back_closes_it() {
    let mut session = ConsoleSession::new();
    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    let (play_plain, _) = render_checksum(&session, 640, 360);
    assert!(tap(&mut session, PAD_SELECT));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(session.is_menu_open());
    assert!(!session.is_help_open());
    assert!(
        !session.tick(1_000),
        "gameplay simulation must freeze while Game Menu modal is open"
    );
    let (play_menu, play_bg) = render_checksum(&session, 640, 360);
    assert_eq!(play_bg, Color::rgb(0, 0, 0));
    assert_ne!(play_plain, play_menu);

    // Pressing Select a second time must NOT close the modal; only B2 (Back) closes it.
    assert!(!tap(&mut session, PAD_SELECT));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    // Select -> Controls: Select does not close; B2 returns to menu; EXIT GAME returns to Launcher.
    assert!(tap(&mut session, PAD_SELECT));
    assert!(tap(&mut session, PAD_DOWN));
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: true,
        }
    );
    assert!(!tap(&mut session, PAD_SELECT));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: true,
        }
    );
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
    assert!(
        !session.tick(2_000),
        "gameplay simulation must freeze while Game Menu modal is open"
    );
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 4 });
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.modal(), ConsoleModal::None);
}

#[test]
fn in_game_select_opens_game_menu_and_only_back_closes_it_in_every_game() {
    for (idx, &game) in GameId::ALL.iter().enumerate() {
        let mut session = ConsoleSession::new();
        let _ = session.select_index(idx);
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(game));

        let (plain_crc, _) = render_checksum(&session, 640, 360);
        assert!(tap(&mut session, PAD_SELECT));
        assert_eq!(
            session.modal(),
            ConsoleModal::Menu { selected: 0 },
            "Select in {game:?} must open GAME MENU"
        );
        let (menu_crc, _) = render_checksum(&session, 640, 360);
        assert_ne!(plain_crc, menu_crc);

        assert!(!tap(&mut session, PAD_SELECT));
        assert_eq!(
            session.modal(),
            ConsoleModal::Menu { selected: 0 },
            "Second Select in {game:?} must NOT close GAME MENU"
        );

        assert!(tap(&mut session, PAD_BACK));
        assert_eq!(
            session.modal(),
            ConsoleModal::None,
            "Button 2 (Back) in {game:?} must close GAME MENU"
        );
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

#[test]
fn badger_kart_setup_controls_button_opens_controller_guide_modal() {
    let kart_idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::BadgerKart)
        .expect("BadgerKart must be in catalog");
    let mut session = ConsoleSession::new();
    let _ = session.select_index(kart_idx);
    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerKart));

    // TRACK (0) -> CLASS (1) -> ITEMS (2): confirming ITEMS keeps console modal closed.
    assert!(tap(&mut session, PAD_DOWN));
    assert!(tap(&mut session, PAD_DOWN));
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::None);
    let (items_crc, _) = render_checksum(&session, 640, 360);

    // Return to Setup (focus stays on ITEMS) and move down once to CONTROLS (3).
    assert!(tap(&mut session, PAD_BACK));
    assert!(tap(&mut session, PAD_DOWN));

    // Confirming CONTROLS opens the graphical Badger Kart Controller Guide modal.
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(
        session.modal(),
        ConsoleModal::Controls {
            return_to_menu: false,
        }
    );
    assert!(session.is_help_open());
    let (controls_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        items_crc, controls_crc,
        "CONTROLS must render the graphical Controller Guide, not ITEMS"
    );

    // B2 closes the Controller Guide cleanly back to Setup (focus still on CONTROLS).
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);

    // Confirming again re-opens the Controller Guide; Select must NOT close it, only B2 does.
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_help_open());
    assert!(!tap(&mut session, PAD_SELECT));
    assert!(session.is_help_open());
    assert!(tap(&mut session, PAD_BACK));
    assert_eq!(session.modal(), ConsoleModal::None);
}
