mod common;

use badger_abi::AudioSource;
use badger_compositor::{AppInput, Color, GameHudLayout, GamepadState, Rect};
use badger_console::{
    ConsoleInput, ConsoleLayout, ConsoleMode, ConsoleSession, GameId, HighScoreEntry,
    HighScoreTable, PlayerName, CONFIRM_GAMEPAD_BUTTON, MENU_GAMEPAD_BUTTON,
};

use common::{
    pad_button, region_stats, render_checksum, tap, PAD_CONFIRM, PAD_IDLE, PAD_RIGHT, PAD_START,
};

#[test]
fn gamepad_navigates_tiles_launches_game_and_returns_via_start_select() {
    let mut session = ConsoleSession::new();
    session.set_connected_gamepads(0b0001);
    assert_eq!(session.connected_gamepad_count(), 1);

    // D-Pad Right selects Bomber Badger (edge-triggered).
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_RIGHT)));
    assert_eq!(session.selected_game(), GameId::BomberBadger);
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_RIGHT)));
    assert_eq!(session.selected_game(), GameId::BomberBadger);

    // Every button except Select (B9) and Confirm (B3) must not launch from the launcher.
    for button in 1u8..=16 {
        if button == MENU_GAMEPAD_BUTTON || button == CONFIRM_GAMEPAD_BUTTON {
            continue;
        }
        assert!(
            !tap(&mut session, pad_button(button)),
            "button B{button} must not launch a game from the launcher"
        );
        assert_eq!(session.mode(), ConsoleMode::Launcher);
    }

    // Only B3 (Confirm) launches Bomber Badger.
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BomberBadger));
    assert!(session.active_game_surface().is_some());

    let (play_hash, top_left) = render_checksum(&session, 640, 360);
    // Bomber Badger starts flush at the left edge (`x = 0`), so `(0, 0)` is part of the arena.
    assert_ne!(top_left, Color::rgb(0, 0, 0));
    assert_ne!(play_hash, 0);

    // Start (bit 9) + Select (bit 8) returns to the console launcher.
    let start_select = GamepadState::new(0, 0, (1 << 8) | (1 << 9));
    assert!(session.handle_input(ConsoleInput::Gamepad(start_select)));
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert!(session.active_game_surface().is_none());
}

#[test]
fn gamepad_long_press_start_and_home_return_to_launcher() {
    let mut session = ConsoleSession::new();
    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    // Short tap of Start (< 800 ms) stays in-game.
    let _ = session.tick(1_000);
    let _ = session.handle_input(ConsoleInput::Gamepad(PAD_START));
    let _ = session.tick(1_400);
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    let _ = session.handle_input(ConsoleInput::Gamepad(PAD_IDLE));
    let _ = session.tick(2_500);
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    // Holding Start (B10) for >= 800 ms exits back to the launcher.
    let _ = session.handle_input(ConsoleInput::Gamepad(PAD_START));
    let _ = session.tick(3_000);
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    assert!(session.tick(3_300));
    assert_eq!(session.mode(), ConsoleMode::Launcher);

    // Home/Guide (B13) exits immediately.
    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    assert!(session.handle_input(ConsoleInput::Gamepad(pad_button(13))));
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn console_session_emits_silence_in_launcher_and_live_pcm_in_badger_maze() {
    let mut session = ConsoleSession::new();
    let mut buf = [[0i16; 2]; 128];

    session.mix_stereo_i16(&mut buf);
    assert!(buf.iter().all(|f| *f == [0, 0]));

    assert!(session.handle_input(ConsoleInput::Confirm));
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
    session.mix_stereo_i16(&mut buf);
    assert!(
        buf.iter().any(|f| f[0] != 0 || f[1] != 0),
        "expected non-zero Badger Maze intro PCM through ConsoleSession::mix_stereo_i16"
    );

    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    session.mix_stereo_i16(&mut buf);
    assert!(buf.iter().all(|f| *f == [0, 0]));
}

#[test]
fn console_session_emits_live_pcm_in_bomber_badger() {
    let mut session = ConsoleSession::new();
    let mut buf = [[0i16; 2]; 128];

    assert!(session.handle_input(ConsoleInput::Right));
    assert_eq!(session.selected_game(), GameId::BomberBadger);
    assert!(session.handle_input(ConsoleInput::Confirm));
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BomberBadger));

    let _ = session.handle_input(ConsoleInput::Confirm);
    let _ = session.handle_input(ConsoleInput::App(AppInput::Char(' ')));

    session.mix_stereo_i16(&mut buf);
    assert!(
        buf.iter().any(|f| f[0] != 0 || f[1] != 0),
        "expected non-zero Bomber Badger SFX PCM through ConsoleSession::mix_stereo_i16"
    );

    assert!(session.handle_input(ConsoleInput::ToggleMenu));
    session.mix_stereo_i16(&mut buf);
    assert!(buf.iter().all(|f| *f == [0, 0]));
}

#[test]
fn badger_maze_tv_gameplay_renders_live_high_score_sidebar_in_right_margin() {
    let mut table = HighScoreTable::empty();
    let _ = table.insert(HighScoreEntry::new(
        PlayerName::from_str_lossy("TIM"),
        500,
        2,
    ));
    let _ = table.insert(HighScoreEntry::new(
        PlayerName::from_str_lossy("EVA"),
        15,
        1,
    ));

    let mut session = ConsoleSession::new();
    session.set_badger_maze_high_scores(table);
    let _ = session.select_index(0);
    session.launch_selected();

    // Derive the right pillarbox sidebar region from the declarative HUD layout rather than
    // hardcoding pixel coordinates.
    let (width, height) = (640u32, 360u32);
    let layout = ConsoleLayout::for_screen(width, height);
    let (surface, meta) = session.active_game_surface().expect("active surface");
    let hud = surface
        .game_hud(meta.game_surface_id())
        .expect("Badger Maze HUD");
    let hud_layout = GameHudLayout::compute_for_hud(
        layout.screen(),
        meta.game_width(),
        meta.game_height(),
        &hud,
    );
    assert_eq!(
        hud_layout.hud_rect().height(),
        0,
        "Badger Maze must render all HUD indicators to the right of the map, not above it"
    );
    let pad = 8 * layout.text_scale();
    let side_x = hud_layout.frame_rect().right() + pad;
    let side_y = 40;
    let sidebar_rect = Rect::new(
        side_x,
        side_y,
        width.saturating_sub(side_x + pad),
        height.saturating_sub(side_y + pad),
    );

    let (before_hash, sidebar_non_black) = region_stats(&session, width, height, sidebar_rect);
    assert!(
        sidebar_non_black > 500,
        "expected live high score sidebar in right margin, found {sidebar_non_black} lit pixels"
    );

    // Steer left and advance ticks to eat 2 dots (20 pts > 15), overtaking EVA.
    assert!(session.handle_input(ConsoleInput::Left));
    for step in 1..=20u64 {
        let _ = session.tick(step * badger_maze::STEP_INTERVAL_MS);
    }

    let (after_hash, _) = region_stats(&session, width, height, sidebar_rect);
    assert_ne!(
        before_hash, after_hash,
        "right-side high score sidebar must visually update when overtaking a saved high score"
    );
}

#[test]
fn bomber_badger_starts_at_left_edge_and_renders_right_standings_sidebar() {
    let (width, height) = (640u32, 360u32);
    let mut session = ConsoleSession::with_screen_size(width, height);
    let _ = session.select_index(1);
    assert_eq!(session.selected_game(), GameId::BomberBadger);
    session.launch_selected();

    let layout = ConsoleLayout::for_screen(width, height);
    let (surface, meta) = session.active_game_surface().expect("active surface");
    let hud = surface
        .game_hud(meta.game_surface_id())
        .expect("Bomber Badger HUD");
    let hud_layout = GameHudLayout::compute_for_hud(
        layout.screen(),
        meta.game_width(),
        meta.game_height(),
        &hud,
    );

    // Arena must start flush at the left edge so the full reserved margin sits on the right.
    assert_eq!(hud_layout.play_rect().x(), 0);
    assert_eq!(hud_layout.frame_rect().x(), 0);

    let pad = 8 * layout.text_scale();
    let side_x = hud_layout.frame_rect().right() + pad;
    let side_y = 40;
    let side_w = width.saturating_sub(side_x + pad);
    assert!(
        side_w >= 92,
        "right sidebar width {side_w} must be wide enough for player standings"
    );
    let sidebar_rect = Rect::new(side_x, side_y, side_w, height.saturating_sub(side_y + pad));

    let (_, sidebar_non_black) = region_stats(&session, width, height, sidebar_rect);
    assert!(
        sidebar_non_black > 500,
        "expected player standings HUD in right margin, found {sidebar_non_black} lit pixels"
    );
}

#[test]
fn badger_fall_launches_renders_hud_and_emits_live_pcm() {
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(2));
    assert_eq!(session.selected_game(), GameId::BadgerFall);
    assert_eq!(session.preview_reel().game(), GameId::BadgerFall);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerFall));

    let (surface, meta) = session.active_game_surface().expect("active Badger Fall");
    assert!(surface.game_hud(meta.game_surface_id()).is_some());

    let (frame0, _) = render_checksum(&session, 640, 360);
    assert!(session.handle_input(ConsoleInput::App(AppInput::Char(' '))));
    let (frame1, _) = render_checksum(&session, 640, 360);
    assert_ne!(frame0, frame1, "hard drop must update rendered frame");

    let mut pcm = [[0i16; 2]; 256];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Badger Fall must emit live stereo PCM audio while playing"
    );
}

#[test]
fn astro_dig_cycles_and_smash_launch_render_hud_and_emit_live_pcm() {
    for target in [
        GameId::AstroBadger,
        GameId::BadgerDig,
        GameId::BadgerCycles,
        GameId::BadgerSmash,
    ] {
        let idx = GameId::ALL
            .iter()
            .position(|&g| g == target)
            .expect("new classic must be in GameId::ALL");
        let mut session = ConsoleSession::with_screen_size(640, 360);
        assert!(session.select_index(idx));
        assert_eq!(session.selected_game(), target);
        assert_eq!(session.preview_reel().game(), target);

        session.launch_selected();
        assert_eq!(session.mode(), ConsoleMode::Playing(target));

        let (surface, meta) = session.active_game_surface().expect("active game surface");
        assert!(
            surface.game_hud(meta.game_surface_id()).is_some(),
            "{target:?} must expose a declarative GameHud"
        );

        let (frame0, _) = render_checksum(&session, 640, 360);

        let _ = session.handle_input(ConsoleInput::App(AppInput::ArrowRight));
        let _ = session.handle_input(ConsoleInput::App(AppInput::Char(' ')));
        for step in 1..=20u64 {
            let _ = session.tick(step * 40);
        }
        let (frame1, _) = render_checksum(&session, 640, 360);
        assert_ne!(frame0, frame1, "{target:?} must animate on input and ticks");

        let mut pcm = [[0i16; 2]; 512];
        session.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "{target:?} must emit live stereo PCM audio while playing"
        );
    }
}

#[test]
fn super_badger_launches_animates_and_emits_live_snes_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::SuperBadger)
        .expect("SuperBadger must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::SuperBadger);
    assert_eq!(session.preview_reel().game(), GameId::SuperBadger);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::SuperBadger));

    let (title_hash, _) = render_checksum(&session, 640, 360);
    // Title -> Overworld Map (first Confirm), then enter 1-1 Badger Island (second Confirm).
    assert!(session.handle_input(ConsoleInput::Confirm));
    let (map_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        title_hash, map_hash,
        "Super Badger must transition from SNES title screen to the interactive Overworld Map"
    );

    assert!(session.handle_input(ConsoleInput::Confirm));
    for step in 1..=60u64 {
        let _ = session.tick(step * 25);
    }
    let _ = session.handle_input(ConsoleInput::Right);
    for step in 61..=75u64 {
        let _ = session.tick(step * 25);
    }
    let (play_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        map_hash, play_hash,
        "Super Badger must transition from Overworld Map into live gameplay"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Super Badger must emit live stereo SNES chiptune PCM audio while playing"
    );
}

#[test]
fn badger_alpine_launches_animates_3d_slope_and_emits_live_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::BadgerAlpine)
        .expect("BadgerAlpine must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::BadgerAlpine);
    assert_eq!(session.preview_reel().game(), GameId::BadgerAlpine);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerAlpine));

    let (start_hash, _) = render_checksum(&session, 640, 360);
    let _ = session.handle_input(ConsoleInput::Right);
    for step in 1..=25u64 {
        let _ = session.tick(step * 25);
    }
    let (carve_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        start_hash, carve_hash,
        "Badger Alpine must animate the 3D alpine slope and carving skier"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Badger Alpine must emit live stereo wind/carve PCM audio while playing"
    );
}

#[test]
fn burnt_badger_launches_navigates_select_map_kitchen_and_emits_live_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::BurntBadger)
        .expect("BurntBadger must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::BurntBadger);
    assert_eq!(session.preview_reel().game(), GameId::BurntBadger);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BurntBadger));

    let (select_hash, _) = render_checksum(&session, 640, 360);
    // Confirm on Character Select -> enters Overworld World Map
    let _ = session.handle_input(ConsoleInput::Confirm);
    let (map_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        select_hash, map_hash,
        "Burnt Badger must transition from Character Select to Overworld Level Map"
    );

    // Confirm on World Map -> enters Level 1-1 Meadow Bistro Kitchen
    let _ = session.handle_input(ConsoleInput::Confirm);
    for step in 1..=10u64 {
        let _ = session.tick(step * 50);
    }
    let (kitchen_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        map_hash, kitchen_hash,
        "Burnt Badger must transition from World Map to live Kitchen gameplay"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Burnt Badger must emit live stereo chiptune PCM audio in the kitchen"
    );
}

#[test]
fn badger_sunset_launches_animates_3d_highway_and_emits_live_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::BadgerSunset)
        .expect("BadgerSunset must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::BadgerSunset);
    assert_eq!(session.preview_reel().game(), GameId::BadgerSunset);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerSunset));

    let (start_hash, _) = render_checksum(&session, 640, 360);
    let _ = session.handle_input(ConsoleInput::Right);
    for step in 1..=25u64 {
        let _ = session.tick(step * 25);
    }
    let (drive_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        start_hash, drive_hash,
        "Badger Sunset must animate the Super-Scaler 3D coastal highway"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Badger Sunset must emit live stereo 80s FM radio & engine PCM audio"
    );
}

#[test]
fn tomb_badger_launches_renders_3d_temple_and_emits_live_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::TombBadger)
        .expect("TombBadger must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::TombBadger);
    assert_eq!(session.preview_reel().game(), GameId::TombBadger);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::TombBadger));

    let (start_hash, _) = render_checksum(&session, 640, 360);
    let _ = session.handle_input(ConsoleInput::Up);
    for step in 1..=12u64 {
        let _ = session.tick(step * 35);
    }
    let (move_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        start_hash, move_hash,
        "Tomb Badger must animate its flat-shaded 3D temple view when moving forward"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Tomb Badger must emit live stereo temple ambience & SFX PCM audio"
    );
}

#[test]
fn badger_zero_launches_runs_4p_splitscreen_and_emits_live_pcm() {
    let idx = GameId::ALL
        .iter()
        .position(|&g| g == GameId::BadgerZero)
        .expect("BadgerZero must be in GameId::ALL");
    let mut session = ConsoleSession::with_screen_size(640, 360);
    session.set_connected_gamepads(0b1111);
    assert!(session.select_index(idx));
    assert_eq!(session.selected_game(), GameId::BadgerZero);
    assert_eq!(session.preview_reel().game(), GameId::BadgerZero);

    session.launch_selected();
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerZero));

    let (setup_hash, _) = render_checksum(&session, 640, 360);
    // Setup -> MachineSelect
    let _ = session.handle_input(ConsoleInput::Confirm);
    let (select_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        setup_hash, select_hash,
        "Badger Zero must transition from Setup to 4P Machine Select"
    );

    // Tap Start (button 10) on pad 0 to launch directly into 4P splitscreen race, then release
    // so ConsoleSession's 800 ms long-press Start exit hold does not trigger.
    let btn_start: u16 = 1 << 9;
    let _ = session.handle_input(ConsoleInput::Gamepad(badger_compositor::GamepadState::new(
        0, 0, btn_start,
    )));
    let _ = session.handle_input(ConsoleInput::Gamepad(badger_compositor::GamepadState::new(
        0, 0, 0,
    )));
    for step in 1..=85u64 {
        let _ = session.tick(step * 33);
    }
    let (race_hash, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        select_hash, race_hash,
        "Badger Zero must render live 4P Mode-7 splitscreen racing"
    );

    let mut pcm = [[0i16; 2]; 512];
    session.mix_stereo_i16(&mut pcm);
    assert!(
        pcm.iter().any(|&[l, r]| l != 0 || r != 0),
        "Badger Zero must emit live stereo anti-grav turbine & synth PCM audio"
    );
}
