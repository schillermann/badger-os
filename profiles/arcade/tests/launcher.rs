mod common;

use badger_compositor::{Color, GamepadState};
use badger_console::{
    ConsoleInput, ConsoleLayout, ConsoleModal, ConsoleMode, ConsoleSession, ConsoleStatusBar,
    GameId, RenderDirty, SCREENSHOT_COUNT, SLIDESHOW_INTERVAL_MS,
};

use common::{render_checksum, tap, PAD_IDLE};

#[test]
fn launcher_renders_black_background_and_changes_screenshots_on_tile_switch() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.selected_game(), GameId::BadgerMaze);
    assert_eq!(session.preview_reel().game(), GameId::BadgerMaze);

    let (badger_maze_hash, bg0) = render_checksum(&session, 640, 360);
    assert_eq!(bg0, Color::rgb(0, 0, 0));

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
    for (idx, game) in GameId::ALL.iter().copied().enumerate() {
        let mut session = ConsoleSession::new();
        for _ in 0..idx {
            assert!(session.handle_input(ConsoleInput::Right));
        }
        assert_eq!(session.selected_game(), game);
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
fn layout_keeps_square_tiles_within_tv_bounds_at_720p_and_360p() {
    for (w, h) in [(640u32, 360u32), (960, 540), (1280, 720)] {
        let layout = ConsoleLayout::for_screen(w, h);
        let side = layout.square_tile_size();
        assert!(side >= 80);
        for i in 0..GameId::ALL.len() {
            let row = i / badger_console::GRID_COLUMNS;
            let scroll_row = row.saturating_sub(badger_console::GRID_VISIBLE_ROWS - 1);
            let tile = layout.grid_tile_placement(i, i, scroll_row).unwrap();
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

    // Opening the Select modal marks ONLY Modal dirty; closing triggers Full redraw.
    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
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
    assert_eq!(
        GameId::BadgerFall.metadata().subtitle(),
        "PUZZLE  ·  1 PLAYER"
    );
    assert_eq!(
        GameId::BadgerFall.metadata().tagline(),
        "STACK FALLING BLOCKS AND CLEAR COMPLETE ROWS"
    );
    assert_eq!(GameId::BadgerFall.screenshot_caption(0), "BLOCK DROP");
    assert_eq!(GameId::BadgerFall.screenshot_caption(1), "STACKING");
    assert_eq!(GameId::BadgerFall.screenshot_caption(2), "LINE CLEAR");

    session.launch_selected();
    let (surface, meta) = session
        .active_game_surface()
        .expect("Badger Maze surface active");
    let hud = surface
        .game_hud(meta.game_surface_id())
        .expect("Badger Maze declarative HUD");
    assert!(hud.metric(0).is_none());
    assert!(hud.lives().is_none());
    let sidebar = hud.sidebar().expect("Badger Maze right-side HUD");
    assert_eq!(sidebar.metric(0).unwrap().label(), "SCORE");
    assert_eq!(sidebar.metric(1).unwrap().label(), "LVL");
    assert!(sidebar.metric(2).is_none());
    assert!(sidebar.lives().is_some());
}

#[test]
fn right_analog_stick_cycles_launcher_screenshots_without_changing_tile() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);
    assert_eq!(session.selected_index(), 0);
    assert_eq!(session.slideshow_frame(), 0);

    let r_left = GamepadState::with_right_stick(0, 0, GamepadState::DIR_LEFT, 0);
    let r_right = GamepadState::with_right_stick(0, 0, GamepadState::DIR_RIGHT, 0);

    for expected in [1usize, 2, 3, 0] {
        assert!(session.handle_input(ConsoleInput::Gamepad(r_right)));
        assert_eq!(session.slideshow_frame(), expected);
        assert_eq!(session.selected_index(), 0);
        assert_eq!(session.mode(), ConsoleMode::Launcher);
        assert_eq!(session.take_render_dirty(), RenderDirty::SelectedTile);
        assert!(!session.handle_input(ConsoleInput::Gamepad(r_right)));
        assert_eq!(session.slideshow_frame(), expected);
        assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    }

    for expected in [3usize, 2] {
        assert!(session.handle_input(ConsoleInput::Gamepad(r_left)));
        assert_eq!(session.slideshow_frame(), expected);
        assert_eq!(session.selected_index(), 0);
        assert_eq!(session.take_render_dirty(), RenderDirty::SelectedTile);
        assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    }
}

#[test]
fn right_analog_stick_has_no_effect_in_modals_or_gameplay() {
    let mut session = ConsoleSession::new();
    let r_left = GamepadState::with_right_stick(0, 0, GamepadState::DIR_LEFT, 0);
    let r_right = GamepadState::with_right_stick(0, 0, GamepadState::DIR_RIGHT, 0);

    // Menu modal ignores right stick.
    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    let _ = session.take_render_dirty();
    assert!(!tap(&mut session, r_right));
    assert!(!tap(&mut session, r_left));
    assert_eq!(session.take_render_dirty(), RenderDirty::None);
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 0 });
    assert!(session.handle_input(ConsoleInput::ToggleMenu));

    // Active gameplay ignores right stick for every game.
    for idx in 0..GameId::ALL.len() {
        let _ = session.select_index(idx);
        session.launch_selected();
        let _ = session.take_render_dirty();
        let (before_hash, _) = render_checksum(&session, 640, 360);

        assert!(!tap(&mut session, r_left));
        assert!(!tap(&mut session, r_right));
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
