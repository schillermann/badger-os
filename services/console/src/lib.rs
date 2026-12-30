//! # `badger-console`
//!
//! Hardware-blind, pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap TV console
//! desktop (`Badger Arcade`) for Badger OS (designed for Raspberry Pi Zero Rev 1.3 HDMI TV output as well
//! as deterministic host/QEMU verification):
//! - Pure black OLED-style background (`#000000`)
//! - Horizontal game preview tiles with procedural zero-heap cover art ([`BuiltinCoverArt`])
//! - Live gameplay screenshot preview strip (3 real stepped snapshots of the selected game via
//!   [`GamePreviewReel`])
//! - Fullscreen aspect-ratio-preserving game mode for `badger-maze` and `bomber-badger` with
//!   uniform `Start + Select` / `Esc` return to the tile launcher.

#![no_std]
#![forbid(unsafe_code)]

pub mod catalog;
pub mod help;
pub mod layout;
pub mod render;
pub mod session;

pub use catalog::{
    BuiltinCoverArt, GameId, GameMetadata, GamePreviewReel, BADGER_MAZE_COVER_ID,
    BOMBER_BADGER_COVER_ID, COVER_HEIGHT, COVER_WIDTH, SCREENSHOT_COUNT,
};
pub use help::{
    ControllerHelpArt, ControllerHelpContext, CONTROLLER_HELP_HEIGHT, CONTROLLER_HELP_SURFACE_ID,
    CONTROLLER_HELP_WIDTH,
};
pub use layout::{
    ConsoleLayout, TilePlacement, GRID_COLUMNS, GRID_VISIBLE_ROWS, MAX_VISIBLE_TILES,
};
pub use render::ConsoleCompositor;
pub use session::{
    ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, ConsoleStatusBar, MenuAction,
    RenderDirty, UsbLinkSpeed, UsbPollDiag, DEFAULT_BUILD_VERSION, GAME_MENU_ACTIONS,
    HELP_GAMEPAD_BUTTON, LAUNCHER_MENU_ACTIONS, MENU_GAMEPAD_BUTTON, SLIDESHOW_FRAME_COUNT,
    SLIDESHOW_INTERVAL_MS,
};

#[cfg(test)]
mod tests {
    extern crate alloc;

    use alloc::vec;
    use badger_compositor::{Color, Framebuffer, GamepadState, SliceFramebuffer};

    use super::*;

    fn render_checksum(session: &ConsoleSession, width: u32, height: u32) -> (u64, Color) {
        let mut pixels = vec![0u32; (width * height) as usize];
        let mut fb = SliceFramebuffer::new(&mut pixels, width, height).expect("valid framebuffer");
        ConsoleCompositor::new().render(session, &mut fb);
        let bg = fb.get_pixel(0, 0);
        (fb.checksum(), bg)
    }

    #[test]
    fn launcher_renders_black_background_and_changes_screenshots_on_tile_switch() {
        let mut session = ConsoleSession::new();
        assert_eq!(session.mode(), ConsoleMode::Launcher);
        assert_eq!(session.selected_game(), GameId::BadgerMaze);
        assert_eq!(session.preview_reel().game(), GameId::BadgerMaze);

        let (badger_maze_hash, bg0) = render_checksum(&session, 640, 360);
        assert_eq!(bg0, Color::rgb(0, 0, 0));

        // Selecting the next tile switches to Bomber Badger and updates the 3 gameplay screenshots.
        assert!(session.handle_input(ConsoleInput::Right));
        assert_eq!(session.selected_game(), GameId::BomberBadger);
        assert_eq!(session.preview_reel().game(), GameId::BomberBadger);

        let (bomber_badger_hash, bg1) = render_checksum(&session, 640, 360);
        assert_eq!(bg1, Color::rgb(0, 0, 0));
        assert_ne!(
            badger_maze_hash, bomber_badger_hash,
            "switching game tile must change cover selection and screenshot previews"
        );
    }

    #[test]
    fn three_screenshots_per_game_are_distinct_live_gameplay_frames() {
        for game in GameId::ALL {
            let mut session = ConsoleSession::new();
            if game == GameId::BomberBadger {
                assert!(session.handle_input(ConsoleInput::Right));
            }
            let reel = session.preview_reel();
            let (surface_id, w, h) = reel.surface_spec();
            let mut hashes = [0u64; SCREENSHOT_COUNT];
            for (slot, hash) in hashes.iter_mut().enumerate() {
                let src = reel.screenshot(slot);
                let mut acc = 0xcbf2_9ce4_8422_2325u64;
                for y in (0..h).step_by(4) {
                    for x in (0..w).step_by(4) {
                        acc ^= u64::from(src.sample(surface_id, x, y).raw());
                        acc = acc.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
                *hash = acc;
            }
            assert_ne!(hashes[0], hashes[1], "{game:?} shot 0 and 1 must differ");
            assert_ne!(hashes[1], hashes[2], "{game:?} shot 1 and 2 must differ");
            assert_ne!(hashes[0], hashes[2], "{game:?} shot 0 and 2 must differ");
        }
    }

    #[test]
    fn gamepad_navigates_tiles_launches_game_and_returns_via_start_select() {
        let mut session = ConsoleSession::new();
        session.set_connected_gamepads(0b0001);
        assert_eq!(session.connected_gamepad_count(), 1);

        // D-Pad Right selects Bomber Badger (edge-triggered).
        let right = GamepadState::new(0, GamepadState::DIR_RIGHT, 0);
        assert!(session.handle_input(ConsoleInput::Gamepad(right)));
        assert_eq!(session.selected_game(), GameId::BomberBadger);
        // Holding Right does not double-advance.
        assert!(!session.handle_input(ConsoleInput::Gamepad(right)));
        assert_eq!(session.selected_game(), GameId::BomberBadger);

        // Release and press Button 1 (Cross/A) to launch Bomber Badger.
        assert!(!session.handle_input(ConsoleInput::Gamepad(GamepadState::new(0, 0, 0))));
        assert!(session.handle_input(ConsoleInput::Gamepad(GamepadState::new(0, 0, 1))));
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BomberBadger));
        assert!(session.active_game_surface().is_some());

        // Playing mode renders cleanly with pure black outer TV margins.
        let (play_hash, play_bg) = render_checksum(&session, 640, 360);
        assert_eq!(play_bg, Color::rgb(0, 0, 0));
        assert_ne!(play_hash, 0);

        // Start (bit 9) + Select (bit 8) returns to the console launcher.
        let start_select = GamepadState::new(0, 0, (1 << 8) | (1 << 9));
        assert!(session.handle_input(ConsoleInput::Gamepad(start_select)));
        assert_eq!(session.mode(), ConsoleMode::Launcher);
        assert!(session.active_game_surface().is_none());
    }

    #[test]
    fn layout_keeps_square_tiles_within_tv_bounds_at_720p_and_360p() {
        for (w, h) in [(640u32, 360u32), (960, 540), (1280, 720)] {
            let layout = ConsoleLayout::for_screen(w, h);
            let side = layout.square_tile_size();
            assert!(side >= 80);
            for i in 0..GameId::ALL.len() {
                let tile = layout.grid_tile_placement(i, 0, 0).unwrap();
                assert_eq!(tile.outer().width(), tile.outer().height());
                assert_eq!(tile.outer().width(), side);
                assert!(tile.outer().right() <= w);
                assert!(tile.outer().bottom() <= h);
                assert!(!tile.cover().is_empty());
            }
        }
    }

    #[test]
    fn selected_tile_runs_in_tile_slideshow_with_granular_dirty_regions() {
        let mut session = ConsoleSession::new();
        assert_eq!(session.take_render_dirty(), RenderDirty::Full);
        assert_eq!(session.slideshow_frame(), 0);

        // First tick anchors the slideshow timer; advancing by SLIDESHOW_INTERVAL_MS switches
        // from cover art (0) to screenshot 1 (1) and marks ONLY SelectedTile dirty.
        assert!(!session.tick(1_000));
        assert!(session.tick(1_000 + SLIDESHOW_INTERVAL_MS));
        assert_eq!(session.slideshow_frame(), 1);
        assert_eq!(session.take_render_dirty(), RenderDirty::SelectedTile);

        // Status bar updates mark ONLY Footer dirty.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0", 5, None));
        assert_eq!(session.take_render_dirty(), RenderDirty::Footer);

        // Opening the Select modal marks ONLY Modal dirty.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        assert_eq!(session.take_render_dirty(), RenderDirty::Modal);

        // Closing the modal restores the background via Full redraw.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        assert_eq!(session.take_render_dirty(), RenderDirty::Full);

        // Moving selection on the same scroll page resets slideshow to cover art (0) and marks
        // only LauncherSelection.
        assert!(session.handle_input(ConsoleInput::Right));
        assert_eq!(session.slideshow_frame(), 0);
        assert_eq!(
            session.take_render_dirty(),
            RenderDirty::LauncherSelection { prev: 0, next: 1 }
        );
    }

    #[test]
    fn launcher_localizes_metadata_captions_and_hud_for_de_and_en() {
        let de = ConsoleSession::with_language(badger_abi::LanguageTag::DE);
        let en = ConsoleSession::with_language(badger_abi::LanguageTag::EN);

        assert_ne!(
            de.selected_metadata().subtitle(),
            en.selected_metadata().subtitle()
        );
        assert_ne!(
            GameId::BadgerMaze.screenshot_caption(0, badger_abi::LanguageTag::DE),
            GameId::BadgerMaze.screenshot_caption(0, badger_abi::LanguageTag::EN)
        );
        assert_ne!(
            render_checksum(&de, 640, 360).0,
            render_checksum(&en, 640, 360).0
        );
    }

    #[test]
    fn gamepad_long_press_start_and_home_return_to_launcher() {
        let mut session = ConsoleSession::new();
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

        // Short tap of Start (< 800 ms) stays in-game.
        let _ = session.tick(1_000);
        let start = GamepadState::new(0, 0, 1 << 9);
        let _ = session.handle_input(ConsoleInput::Gamepad(start));
        let _ = session.tick(1_400);
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        let _ = session.handle_input(ConsoleInput::Gamepad(GamepadState::new(0, 0, 0)));
        let _ = session.tick(2_500);
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

        // Holding Start (B10) for >= 800 ms exits back to the launcher.
        let _ = session.handle_input(ConsoleInput::Gamepad(start));
        let _ = session.tick(3_000);
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        assert!(session.tick(3_300));
        assert_eq!(session.mode(), ConsoleMode::Launcher);

        // Relaunch and verify Home/Guide (B13) exits immediately.
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        let home = GamepadState::new(0, 0, 1 << 12);
        assert!(session.handle_input(ConsoleInput::Gamepad(home)));
        assert_eq!(session.mode(), ConsoleMode::Launcher);
    }

    #[test]
    fn hama_select_button_opens_launcher_and_in_game_menu_modals_with_english_labels() {
        let mut session = ConsoleSession::new();
        let select = GamepadState::new(0, 0, 1 << (MENU_GAMEPAD_BUTTON - 1));
        let down = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
        let confirm = GamepadState::new(0, 0, 1 << 0);
        let back = GamepadState::new(0, 0, 1 << 3);
        let idle = GamepadState::new(0, 0, 0);

        // Verify all menu labels are strictly English.
        assert_eq!(MenuAction::Cancel.label(), "CANCEL");
        assert_eq!(MenuAction::Controls.label(), "CONTROLS");
        assert_eq!(MenuAction::ExitGame.label(), "EXIT GAME");
        assert_eq!(MenuAction::PowerOff.label(), "POWER OFF");
        assert_eq!(
            session.menu_actions(),
            &[
                MenuAction::Cancel,
                MenuAction::Controls,
                MenuAction::PowerOff
            ]
        );

        // 1. In Launcher: pressing Select (B9) opens the menu modal and visibly renders it.
        let (launcher_plain, _) = render_checksum(&session, 640, 360);
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
        assert!(session.is_menu_open());
        let (launcher_menu_0, bg_menu) = render_checksum(&session, 640, 360);
        assert_eq!(bg_menu, Color::rgb(0, 0, 0));
        assert_ne!(launcher_plain, launcher_menu_0);

        // Moving down to "CONTROLS" and confirming opens the Controller Guide; B4 returns to menu.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
        let (launcher_menu_1, _) = render_checksum(&session, 640, 360);
        assert_ne!(launcher_menu_0, launcher_menu_1);
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(
            session.modal(),
            ConsoleModal::Controls {
                return_to_menu: true
            }
        );
        assert!(session.is_help_open());
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(back)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });

        // Moving down to "POWER OFF" and confirming sets the one-shot power-off request.
        assert!(!session.take_power_off_request());
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert!(session.take_power_off_request());
        assert!(!session.take_power_off_request());

        // 2. In Gameplay: Select opens Game Menu with [CANCEL, CONTROLS, EXIT GAME].
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        assert_eq!(
            session.menu_actions(),
            &[
                MenuAction::Cancel,
                MenuAction::Controls,
                MenuAction::ExitGame
            ]
        );

        let (play_plain, _) = render_checksum(&session, 640, 360);
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
        assert!(
            !session.tick(1_000),
            "gameplay simulation must freeze while Game Menu modal is open"
        );
        let (play_menu, play_bg) = render_checksum(&session, 640, 360);
        assert_eq!(play_bg, Color::rgb(0, 0, 0));
        assert_ne!(play_plain, play_menu);

        // Confirming default "CANCEL" resumes gameplay.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

        // Reopen with Select, move down twice to "EXIT GAME", confirm -> returns to Launcher.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.mode(), ConsoleMode::Launcher);
        assert_eq!(session.modal(), ConsoleModal::None);
    }

    #[test]
    fn reserved_l1_button_toggles_centered_controller_help_modal_in_launcher_and_gameplay() {
        let mut session = ConsoleSession::new();
        let l1 = GamepadState::new(0, 0, 1 << (HELP_GAMEPAD_BUTTON - 1));
        let idle = GamepadState::new(0, 0, 0);

        // 1. In Launcher: L1 toggles Help modal open/closed and visibly renders the overlay.
        assert!(!session.is_help_open());
        let (launcher_plain, bg_plain) = render_checksum(&session, 640, 360);
        assert_eq!(bg_plain, Color::rgb(0, 0, 0));

        assert!(session.handle_input(ConsoleInput::Gamepad(l1)));
        assert!(session.is_help_open());
        let (launcher_help, bg_help) = render_checksum(&session, 640, 360);
        assert_eq!(bg_help, Color::rgb(0, 0, 0));
        assert_ne!(launcher_plain, launcher_help);

        // Holding L1 does not double-toggle; releasing & pressing L1 closes the modal.
        assert!(!session.handle_input(ConsoleInput::Gamepad(l1)));
        assert!(session.is_help_open());
        assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        assert!(session.handle_input(ConsoleInput::Gamepad(l1)));
        assert!(!session.is_help_open());
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));

        // 2. In Gameplay: L1 opens Help modal, freezes gameplay ticks, and renders over gameplay.
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        let (play_plain, _) = render_checksum(&session, 640, 360);

        assert!(session.handle_input(ConsoleInput::Gamepad(l1)));
        assert!(session.is_help_open());
        assert!(
            !session.tick(1_000),
            "gameplay simulation must freeze while Controller Help modal is open"
        );
        let (play_help, play_help_bg) = render_checksum(&session, 640, 360);
        assert_eq!(play_help_bg, Color::rgb(0, 0, 0));
        assert_ne!(play_plain, play_help);

        // Closing via L1 resumes gameplay cleanly.
        assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        assert!(session.handle_input(ConsoleInput::Gamepad(l1)));
        assert!(!session.is_help_open());
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    }

    #[test]
    fn footer_renders_build_version_and_live_usb_diagnostics_in_launcher() {
        let mut session = ConsoleSession::new();
        session.set_build_version("V0.1.0-TEST123");
        let _ = session.take_dirty();
        let (base_hash, _) = render_checksum(&session, 640, 360);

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
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 5, Some(diag)));
        assert!(session.take_dirty());
        let (diag_hash, bg) = render_checksum(&session, 640, 360);
        assert_eq!(bg, Color::rgb(0, 0, 0));
        assert_ne!(
            base_hash, diag_hash,
            "live uptime and USB telemetry must visibly update the launcher footer"
        );

        // Identical status update must not mark dirty again.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 5, Some(diag)));
        assert!(!session.take_dirty());
    }
}
