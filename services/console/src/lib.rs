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
pub mod storage;

pub use badger_maze::{
    HighScoreEntry, HighScoreTable, PlayerName, HIGH_SCORE_SLOTS, HIGH_SCORE_WIRE_BYTES,
};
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
    RenderDirty, UsbLinkSpeed, UsbPollDiag, BACK_GAMEPAD_BUTTON, CONFIRM_GAMEPAD_BUTTON,
    DEFAULT_BUILD_VERSION, GAME_MENU_ACTIONS, LAUNCHER_MENU_ACTIONS, MENU_GAMEPAD_BUTTON,
    SLIDESHOW_FRAME_COUNT, SLIDESHOW_INTERVAL_MS, START_GAMEPAD_BUTTON,
};
pub use storage::{
    ConsoleGameStore, ConsoleSettings, BADGER_MAZE_DATA_ROOT, BOMBER_BADGER_DATA_ROOT,
    CONSOLE_SETTINGS_ROOT,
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

        // Release and verify every button except Select (B9) and Confirm (B3) — including Start
        // (B10) — does NOT launch a game from the launcher.
        assert!(!session.handle_input(ConsoleInput::Gamepad(GamepadState::new(0, 0, 0))));
        for button in 1u8..=16 {
            if button == MENU_GAMEPAD_BUTTON || button == CONFIRM_GAMEPAD_BUTTON {
                continue;
            }
            let pressed = GamepadState::new(0, 0, 1u16 << (button - 1));
            assert!(
                !session.handle_input(ConsoleInput::Gamepad(pressed)),
                "button B{button} must not launch a game from the launcher"
            );
            assert_eq!(session.mode(), ConsoleMode::Launcher);
            assert!(!session.handle_input(ConsoleInput::Gamepad(GamepadState::new(0, 0, 0))));
        }

        // Only B3 (Confirm) launches Bomber Badger from the launcher.
        let confirm = GamepadState::new(0, 0, 1u16 << (CONFIRM_GAMEPAD_BUTTON - 1));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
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

        // Status bar updates do not dirty the launcher while the ABOUT modal is closed.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0", 5, None));
        assert_eq!(session.take_render_dirty(), RenderDirty::None);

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
    fn badger_arcade_uses_english_metadata_captions_and_in_game_hud() {
        let mut session = ConsoleSession::new();

        assert_eq!(
            session.selected_metadata().subtitle(),
            "ARCADE  ·  1 PLAYER"
        );
        assert_eq!(
            session.selected_metadata().tagline(),
            "EAT EVERY PELLET AND OUTSMART THE BUGS"
        );
        assert_eq!(GameId::BadgerMaze.screenshot_caption(0), "MAZE START");
        assert_eq!(GameId::BadgerMaze.screenshot_caption(1), "BUG CHASE");
        assert_eq!(
            GameId::BomberBadger.metadata().subtitle(),
            "ACTION  ·  1-4 PLAYERS"
        );
        assert_eq!(
            GameId::BomberBadger.metadata().tagline(),
            "DROP BOMBS AND BE THE LAST BADGER STANDING"
        );
        assert_eq!(GameId::BomberBadger.screenshot_caption(1), "DROP BOMBS");
        assert_eq!(GameId::BomberBadger.screenshot_caption(2), "EXPLOSIONS");

        // Launched Badger Maze exposes English HUD metrics (SCORE / HIGH SCORE / LIVES).
        session.launch_selected();
        let (surface, meta) = session
            .active_game_surface()
            .expect("Badger Maze surface active");
        let hud = surface
            .game_hud(meta.game_surface_id())
            .expect("Badger Maze declarative HUD");
        assert_eq!(hud.metric(0).unwrap().label(), "SCORE");
        assert_eq!(hud.metric(1).unwrap().label(), "HIGH SCORE");
        assert_eq!(hud.metric(2).unwrap().label(), "LVL");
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
        let start = GamepadState::new(0, 0, 1 << (START_GAMEPAD_BUTTON - 1));
        let down = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
        let b1 = GamepadState::new(0, 0, 1 << 0);
        let back = GamepadState::new(0, 0, 1 << (BACK_GAMEPAD_BUTTON - 1));
        let confirm = GamepadState::new(0, 0, 1 << (CONFIRM_GAMEPAD_BUTTON - 1));
        let b4 = GamepadState::new(0, 0, 1 << 3);
        let idle = GamepadState::new(0, 0, 0);

        // Verify all menu labels are strictly English.
        assert_eq!(MenuAction::Cancel.label(), "CANCEL");
        assert_eq!(MenuAction::Sound.label(), "SOUND");
        assert_eq!(MenuAction::Controls.label(), "CONTROLS");
        assert_eq!(MenuAction::About.label(), "ABOUT");
        assert_eq!(MenuAction::ExitGame.label(), "EXIT GAME");
        assert_eq!(MenuAction::PowerOff.label(), "POWER OFF");
        assert_eq!(
            session.menu_actions(),
            &[
                MenuAction::Cancel,
                MenuAction::Sound,
                MenuAction::Controls,
                MenuAction::About,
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

        // Select, B1, B4, and Start must be ignored inside the Menu modal.
        for ignored in [select, b1, b4, start] {
            let _ = session.handle_input(ConsoleInput::Gamepad(idle));
            assert!(!session.handle_input(ConsoleInput::Gamepad(ignored)));
            assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
        }

        // B2 always exits/closes the Menu modal; reopen with Select.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(back)));
        assert_eq!(session.modal(), ConsoleModal::None);
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });

        // Moving down to "SOUND" (1), then "CONTROLS" (2) and confirming with B3 opens the
        // Controller Guide; Select, B1, B3 (confirm), B4, and Start must not close it, while B2
        // (back) returns to the menu on CONTROLS.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
        let (launcher_menu_1, _) = render_checksum(&session, 640, 360);
        assert_ne!(launcher_menu_0, launcher_menu_1);
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(
            session.modal(),
            ConsoleModal::Controls {
                return_to_menu: true
            }
        );
        assert!(session.is_help_open());
        for ignored in [select, b1, confirm, b4, start] {
            let _ = session.handle_input(ConsoleInput::Gamepad(idle));
            assert!(!session.handle_input(ConsoleInput::Gamepad(ignored)));
            assert_eq!(
                session.modal(),
                ConsoleModal::Controls {
                    return_to_menu: true
                }
            );
        }
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(back)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 2 });

        // Move down to "ABOUT" (3) and confirm with B3 -> opens ABOUT modal; only B2 returns to
        // menu on ABOUT (B3 and other buttons do not close it).
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::About);
        assert!(session.is_about_open());
        for ignored in [select, b1, confirm, b4, start] {
            let _ = session.handle_input(ConsoleInput::Gamepad(idle));
            assert!(!session.handle_input(ConsoleInput::Gamepad(ignored)));
            assert_eq!(session.modal(), ConsoleModal::About);
        }
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(back)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

        // Move down to "POWER OFF" (4) and confirm with B3 -> sets power-off request.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(!session.take_power_off_request());
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 4 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert!(session.take_power_off_request());
        assert!(!session.take_power_off_request());

        // 2. In Gameplay: Select opens Game Menu with [CANCEL, SOUND, CONTROLS, ABOUT, EXIT GAME].
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        assert_eq!(
            session.menu_actions(),
            &[
                MenuAction::Cancel,
                MenuAction::Sound,
                MenuAction::Controls,
                MenuAction::About,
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

        // Confirming default "CANCEL" with B3 resumes gameplay.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

        // Reopen with Select, move down four times to "EXIT GAME" (4), confirm with B3 -> Launcher.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        for _ in 0..4 {
            let _ = session.handle_input(ConsoleInput::Gamepad(idle));
            assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        }
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 4 });
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.mode(), ConsoleMode::Launcher);
        assert_eq!(session.modal(), ConsoleModal::None);
    }

    #[test]
    fn l1_button_is_unmapped_and_uart_toggle_help_still_works() {
        let mut session = ConsoleSession::new();
        let l1 = GamepadState::new(0, 0, 1 << 4);
        let idle = GamepadState::new(0, 0, 0);

        // 1. In Launcher: L1 has no duplicate binding and must not open the Controller Guide.
        assert!(!session.is_help_open());
        assert!(!session.handle_input(ConsoleInput::Gamepad(l1)));
        assert_eq!(session.modal(), ConsoleModal::None);
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));

        // 2. In Gameplay: L1 also does not open any modal; ToggleHelp UART shortcut still works.
        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        let _ = session.handle_input(ConsoleInput::Gamepad(l1));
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

        // Closing via MenuBack resumes gameplay cleanly.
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
        // Updating diagnostics while the ABOUT modal is closed leaves the launcher clean.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 5, None));
        assert!(!session.take_dirty());
        let (launcher_after, _) = render_checksum(&session, 640, 360);
        assert_eq!(launcher_before, launcher_after);

        // Open Select menu -> ABOUT modal (index 3).
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        for _ in 0..3 {
            assert!(session.handle_input(ConsoleInput::Down));
        }
        assert!(session.handle_input(ConsoleInput::Confirm));
        assert_eq!(session.modal(), ConsoleModal::About);
        let _ = session.take_dirty();
        let (about_base_hash, _) = render_checksum(&session, 640, 360);

        // Live uptime + USB telemetry update marks ONLY Modal dirty and visibly updates ABOUT.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 6, Some(diag)));
        assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
        let (about_diag_hash, bg) = render_checksum(&session, 640, 360);
        assert_eq!(bg, Color::rgb(0, 0, 0));
        assert_ne!(
            about_base_hash, about_diag_hash,
            "live uptime and USB telemetry must visibly update the ABOUT modal"
        );

        // Identical status update must not mark dirty again.
        session.update_status_bar(ConsoleStatusBar::new("V0.1.0-TEST123", 6, Some(diag)));
        assert!(!session.take_dirty());
    }

    #[test]
    fn badger_maze_high_scores_persist_across_launcher_roundtrip_and_flag_sd_save() {
        let mut session = ConsoleSession::new();
        let mut initial = HighScoreTable::empty();
        initial.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("ADA"),
            500,
            2,
        ));
        session.set_badger_maze_high_scores(initial);
        assert_eq!(session.badger_maze_high_scores().top_score(), 500);

        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

        // Drive Badger Maze until NameEntry triggers, confirm default name, and check dirty flag.
        let _ = session.handle_input(ConsoleInput::Left);
        for t in 1..=12_000u64 {
            let _ = session.tick(t * 25);
        }
        assert!(session.handle_input(ConsoleInput::Confirm));
        let updated = session
            .take_dirty_badger_maze_scores()
            .expect("committing a high score must emit an SD persistence snapshot");
        assert_eq!(updated.count(), 2);
        assert!(session.take_dirty_badger_maze_scores().is_none());

        // Returning to launcher and relaunching keeps the updated Hall of Fame.
        session.return_to_launcher();
        assert_eq!(session.badger_maze_high_scores(), updated);
        session.launch_selected();
        assert_eq!(session.badger_maze_high_scores(), updated);
    }

    #[test]
    fn badger_store_isolates_per_game_data_and_survives_remount_and_gc() {
        use badger_store::{FakeRamDisk, LogStore};

        let disk = FakeRamDisk::<64>::new();
        let mut store = LogStore::<_, 64, 8, 8, 4>::format(disk, 8).expect("format badger-store");

        // 1. Save Badger Maze Hall of Fame and Bomber Badger custom save blob independently.
        let mut scores = HighScoreTable::empty();
        scores.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("MAX"),
            2_400,
            4,
        ));
        {
            let mut game_store = ConsoleGameStore::new(&mut store);
            game_store
                .save_badger_maze_scores(scores)
                .expect("save badger maze");
            game_store
                .save_game_data(GameId::BomberBadger, b"BOMBER-SAVE-V1")
                .expect("save bomber badger");
        }

        // 2. Repeated updates trigger automatic crash-safe GC without losing either game's data.
        for run in 1..=20u32 {
            let mut next = scores;
            next.insert(HighScoreEntry::new(
                PlayerName::from_str_lossy("EVA"),
                100 * run,
                1,
            ));
            ConsoleGameStore::new(&mut store)
                .save_badger_maze_scores(next)
                .expect("auto-gc save");
            scores = next;
        }

        // 3. Remount from raw disk and verify both games' data survived intact.
        let raw_disk = store.into_device();
        let mut remounted = LogStore::<_, 64, 8, 8, 4>::mount(raw_disk).expect("remount");
        let mut game_store = ConsoleGameStore::new(&mut remounted);

        let loaded_scores = game_store
            .load_badger_maze_scores()
            .expect("load badger maze");
        assert_eq!(loaded_scores, scores);

        let mut bomber_buf = [0u8; 32];
        let bomber_len = game_store
            .load_game_data(GameId::BomberBadger, &mut bomber_buf)
            .expect("load bomber badger")
            .expect("bomber badger data present");
        assert_eq!(&bomber_buf[..bomber_len], b"BOMBER-SAVE-V1");
    }

    #[test]
    fn console_session_emits_silence_in_launcher_and_live_pcm_in_badger_maze() {
        use badger_abi::AudioSource;

        let mut session = ConsoleSession::new();
        let mut buf = [[0i16; 2]; 128];

        // Launcher emits pure silence.
        session.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|f| *f == [0, 0]));

        // Launch Badger Maze (selected index 0): intro melody emits non-zero PCM.
        assert!(session.handle_input(ConsoleInput::Confirm));
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
        session.mix_stereo_i16(&mut buf);
        assert!(
            buf.iter().any(|f| f[0] != 0 || f[1] != 0),
            "expected non-zero Badger Maze intro PCM through ConsoleSession::mix_stereo_i16"
        );

        // Opening the centered Game Menu modal pauses gameplay and mutes output.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        session.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|f| *f == [0, 0]));
    }

    #[test]
    fn console_session_emits_live_pcm_in_bomber_badger() {
        use badger_abi::AudioSource;

        let mut session = ConsoleSession::new();
        let mut buf = [[0i16; 2]; 128];

        // Select and launch Bomber Badger (tile index 1).
        assert!(session.handle_input(ConsoleInput::Right));
        assert_eq!(session.selected_game(), GameId::BomberBadger);
        assert!(session.handle_input(ConsoleInput::Confirm));
        assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BomberBadger));

        // Transition from Ready -> Playing and drop a bomb to trigger bomb-place SFX.
        let _ = session.handle_input(ConsoleInput::Right);
        let _ = session.handle_input(ConsoleInput::App(badger_compositor::AppInput::Char(' ')));

        session.mix_stereo_i16(&mut buf);
        assert!(
            buf.iter().any(|f| f[0] != 0 || f[1] != 0),
            "expected non-zero Bomber Badger SFX PCM through ConsoleSession::mix_stereo_i16"
        );

        // Opening the centered Game Menu modal mutes Bomber Badger output.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        session.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|f| *f == [0, 0]));
    }

    #[test]
    fn sound_menu_button_adjusts_volume_via_dpad_and_scales_audio_output() {
        use badger_abi::{AudioSource, AudioVolume};

        let mut session = ConsoleSession::new();
        assert_eq!(session.audio_volume(), AudioVolume::DEFAULT);

        let select = GamepadState::new(0, 0, 1 << (MENU_GAMEPAD_BUTTON - 1));
        let down = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
        let left = GamepadState::new(0, GamepadState::DIR_LEFT, 0);
        let right = GamepadState::new(0, GamepadState::DIR_RIGHT, 0);
        let confirm = GamepadState::new(0, 0, 1 << (CONFIRM_GAMEPAD_BUTTON - 1));
        let idle = GamepadState::new(0, 0, 0);

        // Open menu and focus SOUND (index 1).
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
        let (crc_75, _) = render_checksum(&session, 640, 360);

        // Left lowers volume by 10% (75 -> 65) and visibly updates the modal.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(left)));
        assert_eq!(session.audio_volume().percent(), 65);
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 1 });
        let (crc_65, _) = render_checksum(&session, 640, 360);
        assert_ne!(crc_75, crc_65);

        // Right raises volume by 10% (65 -> 75).
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(right)));
        assert_eq!(session.audio_volume().percent(), 75);

        // Lower volume all the way to 0% (OFF) via Left, then press B3 on SOUND to close modal.
        for _ in 0..8 {
            let _ = session.handle_input(ConsoleInput::Gamepad(idle));
            let _ = session.handle_input(ConsoleInput::Gamepad(left));
        }
        assert_eq!(session.audio_volume().percent(), 0);
        assert!(session.audio_volume().is_silent());
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(confirm)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert_eq!(session.audio_volume().percent(), 0);

        // Launch Badger Maze: at 0% volume output is pure silence.
        session.launch_selected();
        let mut buf = [[0i16; 2]; 128];
        session.mix_stereo_i16(&mut buf);
        assert!(buf.iter().all(|f| *f == [0, 0]));

        // Open Game Menu, raise volume to 20% via Right on SOUND, confirm closes modal -> live PCM.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        assert!(session.handle_input(ConsoleInput::Down));
        assert!(session.handle_input(ConsoleInput::Right));
        assert!(session.handle_input(ConsoleInput::Right));
        assert_eq!(session.audio_volume().percent(), 20);
        assert!(session.handle_input(ConsoleInput::Confirm));
        assert_eq!(session.modal(), ConsoleModal::None);
        session.mix_stereo_i16(&mut buf);
        assert!(buf.iter().any(|f| f[0] != 0 || f[1] != 0));
    }

    #[test]
    fn console_settings_volume_persists_across_remount_and_flags_dirty_only_on_user_change() {
        use badger_abi::AudioVolume;
        use badger_store::{FakeRamDisk, LogStore};

        // 1. Wire format round-trip and validation.
        let encoded = ConsoleSettings::new(AudioVolume::clamped(35)).encode();
        assert_eq!(
            ConsoleSettings::decode(&encoded),
            Some(ConsoleSettings::new(AudioVolume::clamped(35)))
        );
        let mut corrupt = encoded;
        corrupt[0] = b'X';
        assert_eq!(ConsoleSettings::decode(&corrupt), None);
        let mut out_of_range = encoded;
        out_of_range[10] = 101;
        assert_eq!(ConsoleSettings::decode(&out_of_range), None);

        // 2. Loading persisted volume into ConsoleSession must not flag dirty. Adjusting volume
        //    with D-Pad previews live audio but does NOT flag SD persistence until Button 3
        //    (`CONFIRM_GAMEPAD_BUTTON`) is pressed on SOUND.
        let mut session = ConsoleSession::new();
        assert_eq!(session.take_dirty_audio_volume(), None);
        session.restore_audio_volume(AudioVolume::clamped(40));
        assert_eq!(session.audio_volume().percent(), 40);
        assert_eq!(session.take_dirty_audio_volume(), None);

        let select = GamepadState::new(0, 0, 1 << (MENU_GAMEPAD_BUTTON - 1));
        let down = GamepadState::new(0, GamepadState::DIR_DOWN, 0);
        let right = GamepadState::new(0, GamepadState::DIR_RIGHT, 0);
        let button3 = GamepadState::new(0, 0, 1 << (CONFIRM_GAMEPAD_BUTTON - 1));
        let idle = GamepadState::new(0, 0, 0);

        // Open menu, focus SOUND, raise 40 -> 50 -> 60 without confirming: not dirty yet.
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(right)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(right)));
        assert_eq!(session.audio_volume().percent(), 60);
        assert_eq!(session.take_dirty_audio_volume(), None);

        // Closing via MenuBack without pressing Button 3 does not trigger SD save.
        assert!(session.handle_input(ConsoleInput::MenuBack));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert_eq!(session.take_dirty_audio_volume(), None);

        // Re-open menu, focus SOUND, and confirm with Button 3 -> flags SD save once.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(button3)));
        assert_eq!(session.modal(), ConsoleModal::None);
        assert_eq!(
            session.take_dirty_audio_volume(),
            Some(AudioVolume::clamped(60))
        );
        assert_eq!(session.take_dirty_audio_volume(), None);

        // Pressing Button 3 on SOUND again without changing volume must not re-save.
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(select)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(down)));
        let _ = session.handle_input(ConsoleInput::Gamepad(idle));
        assert!(session.handle_input(ConsoleInput::Gamepad(button3)));
        assert_eq!(session.take_dirty_audio_volume(), None);

        // 3. Persist alongside per-game data, survive GC + remount, and verify isolation.
        let disk = FakeRamDisk::<64>::new();
        let mut store = LogStore::<_, 64, 8, 8, 4>::format(disk, 8).expect("format badger-store");

        assert_eq!(
            ConsoleGameStore::new(&mut store)
                .load_console_settings()
                .expect("load default settings"),
            ConsoleSettings::default()
        );

        let mut scores = HighScoreTable::empty();
        scores.insert(HighScoreEntry::new(
            PlayerName::from_str_lossy("VOL"),
            1234,
            1,
        ));
        {
            let mut game_store = ConsoleGameStore::new(&mut store);
            game_store
                .save_badger_maze_scores(scores)
                .expect("save badger maze");
            for step in (0..=100).step_by(10) {
                game_store
                    .save_console_settings(ConsoleSettings::new(AudioVolume::clamped(step)))
                    .expect("save console settings with auto-gc");
            }
            game_store
                .save_console_settings(ConsoleSettings::new(AudioVolume::clamped(30)))
                .expect("save final volume");
        }

        let raw_disk = store.into_device();
        let mut remounted = LogStore::<_, 64, 8, 8, 4>::mount(raw_disk).expect("remount");
        let mut game_store = ConsoleGameStore::new(&mut remounted);
        let loaded_settings = game_store
            .load_console_settings()
            .expect("load console settings");
        assert_eq!(loaded_settings.audio_volume().percent(), 30);
        let loaded_scores = game_store
            .load_badger_maze_scores()
            .expect("load badger maze scores");
        assert_eq!(loaded_scores, scores);
    }

    #[test]
    fn right_analog_stick_switches_launcher_screenshots_only_and_does_nothing_in_game() {
        let mut session = ConsoleSession::new();
        assert_eq!(session.take_render_dirty(), RenderDirty::Full);
        assert_eq!(session.selected_index(), 0);
        assert_eq!(session.slideshow_frame(), 0);

        let idle = GamepadState::new(0, 0, 0);
        let r_left = GamepadState::with_right_stick(0, 0, GamepadState::DIR_LEFT, 0);
        let r_right = GamepadState::with_right_stick(0, 0, GamepadState::DIR_RIGHT, 0);

        // Launcher: Right Analog Stick Right advances slides (0 -> 1 -> 2 -> 3 -> 0)
        // without changing selected tile or launching a game, marking only SelectedTile dirty.
        for expected in [1usize, 2, 3, 0] {
            assert!(session.handle_input(ConsoleInput::Gamepad(r_right)));
            assert_eq!(session.slideshow_frame(), expected);
            assert_eq!(session.selected_index(), 0);
            assert_eq!(session.mode(), ConsoleMode::Launcher);
            assert_eq!(session.take_render_dirty(), RenderDirty::SelectedTile);
            // Holding the right stick does not double-advance.
            assert!(!session.handle_input(ConsoleInput::Gamepad(r_right)));
            assert_eq!(session.slideshow_frame(), expected);
            assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        }

        // Launcher: Right Analog Stick Left steps backward (0 -> 3 -> 2).
        for expected in [3usize, 2] {
            assert!(session.handle_input(ConsoleInput::Gamepad(r_left)));
            assert_eq!(session.slideshow_frame(), expected);
            assert_eq!(session.selected_index(), 0);
            assert_eq!(session.take_render_dirty(), RenderDirty::SelectedTile);
            assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        }

        // Menu modal: Right Analog Stick does nothing.
        assert!(session.handle_input(ConsoleInput::ToggleMenu));
        let _ = session.take_render_dirty();
        assert!(!session.handle_input(ConsoleInput::Gamepad(r_right)));
        assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        assert!(!session.handle_input(ConsoleInput::Gamepad(r_left)));
        assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
        assert_eq!(session.take_render_dirty(), RenderDirty::None);
        assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
        assert!(session.handle_input(ConsoleInput::ToggleMenu));

        // Playing Badger Maze and Bomber Badger: Right Analog Stick does nothing at all.
        for idx in 0..GameId::ALL.len() {
            let _ = session.select_index(idx);
            session.launch_selected();
            let _ = session.take_render_dirty();
            let (before_hash, _) = render_checksum(&session, 640, 360);

            assert!(!session.handle_input(ConsoleInput::Gamepad(r_left)));
            assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
            assert!(!session.handle_input(ConsoleInput::Gamepad(r_right)));
            assert!(!session.handle_input(ConsoleInput::Gamepad(idle)));
            assert_eq!(session.take_render_dirty(), RenderDirty::None);
            let (after_hash, _) = render_checksum(&session, 640, 360);
            assert_eq!(
                before_hash,
                after_hash,
                "right analog stick must have zero effect in {:?}",
                GameId::ALL[idx]
            );
            session.return_to_launcher();
        }
    }

    #[test]
    fn badger_maze_tv_gameplay_renders_live_high_score_sidebar_in_right_margin() {
        let mut table = badger_maze::HighScoreTable::empty();
        let _ = table.insert(badger_maze::HighScoreEntry::new(
            badger_maze::PlayerName::from_str_lossy("TIM"),
            500,
            2,
        ));
        let _ = table.insert(badger_maze::HighScoreEntry::new(
            badger_maze::PlayerName::from_str_lossy("EVA"),
            15,
            1,
        ));

        let mut session = ConsoleSession::new();
        session.set_badger_maze_high_scores(table);
        let _ = session.select_index(0);
        session.launch_selected();

        let compositor = ConsoleCompositor::new();
        let mut pixels_before = vec![0u32; 640 * 360];
        let mut fb_before =
            SliceFramebuffer::new(&mut pixels_before, 640, 360).expect("valid framebuffer");
        compositor.render(&session, &mut fb_before);

        // Right margin beneath `[SELECT] MENU` (`x = 480..632, y = 40..340`) must contain the
        // rendered High Score panel (not pure black).
        let mut sidebar_non_black = 0usize;
        let mut before_sidebar_hash: u64 = 0xcbf2_9ce4_8422_2325;
        for y in 40..340usize {
            for x in 480..632usize {
                let raw = pixels_before[y * 640 + x];
                if (raw & 0x00FF_FFFF) != 0 {
                    sidebar_non_black += 1;
                }
                before_sidebar_hash ^= u64::from(raw);
                before_sidebar_hash = before_sidebar_hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert!(
            sidebar_non_black > 500,
            "expected live high score sidebar in right margin, found {sidebar_non_black} lit pixels"
        );

        // Steer left and advance ticks to eat 2 dots (20 pts > 15), overtaking EVA.
        assert!(session.handle_input(ConsoleInput::Left));
        for step in 1..=20u64 {
            let _ = session.tick(step * badger_maze::STEP_INTERVAL_MS);
        }

        let mut pixels_after = vec![0u32; 640 * 360];
        let mut fb_after =
            SliceFramebuffer::new(&mut pixels_after, 640, 360).expect("valid framebuffer");
        compositor.render(&session, &mut fb_after);
        let mut after_sidebar_hash: u64 = 0xcbf2_9ce4_8422_2325;
        for y in 40..340usize {
            for x in 480..632usize {
                let raw = pixels_after[y * 640 + x];
                after_sidebar_hash ^= u64::from(raw);
                after_sidebar_hash = after_sidebar_hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        assert_ne!(
            before_sidebar_hash, after_sidebar_hash,
            "right-side high score sidebar must visually update when overtaking a saved high score"
        );
    }
}
