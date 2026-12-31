mod common;

use std::collections::BTreeSet;

use badger_abi::{AudioSource, AudioVolume};
use badger_compositor::{Color, Framebuffer, Rect, SliceFramebuffer};
use badger_console::{
    ConsoleCompositor, ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, GameId,
    RenderDirty, SCREENSAVER_FRAME_MS, SCREENSAVER_IDLE_MS,
};

use common::{
    region_stats, render_checksum, tap, PAD_CONFIRM, PAD_DOWN, PAD_IDLE, PAD_RIGHT, PAD_SELECT,
};

#[test]
fn screensaver_activates_after_five_minutes_of_inactivity_and_ignores_idle_gamepad_polls() {
    assert_eq!(SCREENSAVER_IDLE_MS, 5 * 60 * 1_000);

    let mut session = ConsoleSession::new();
    let _ = session.take_render_dirty();

    // Anchor inactivity clock at t = 1_000 ms.
    assert!(!session.tick(1_000));
    assert!(!session.is_screensaver_active());

    // Continuous neutral gamepad polls must NOT prevent the 5-minute idle timeout.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    let _ = session.tick(1_000 + SCREENSAVER_IDLE_MS - 1);
    assert!(!session.is_screensaver_active());
    let _ = session.take_render_dirty();

    // Exactly 5 minutes of inactivity activates the screensaver with a full repaint.
    assert!(session.tick(1_000 + SCREENSAVER_IDLE_MS));
    assert!(session.is_screensaver_active());
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Neutral idle gamepad polls while active must NOT dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    // Pressing Confirm wakes up the screensaver and consumes the input without launching a game.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.selected_game(), GameId::BadgerMaze);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing the wake-up button must also not accidentally launch a game.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn real_user_activity_resets_five_minute_idle_timer() {
    let mut session = ConsoleSession::new();
    assert!(!session.tick(0));

    // User navigates at 4 minutes.
    assert!(session.handle_input(ConsoleInput::Right));
    assert!(!session.tick(240_000));
    assert!(!session.is_screensaver_active());

    // At 8m59s (4m59s since last activity), still inactive.
    let _ = session.tick(240_000 + SCREENSAVER_IDLE_MS - 1);
    assert!(!session.is_screensaver_active());

    // At 9m00s (5m00s since last activity), activates.
    assert!(session.tick(240_000 + SCREENSAVER_IDLE_MS));
    assert!(session.is_screensaver_active());

    // Any discrete keyboard/console input dismisses it without changing selection.
    let selected_before = session.selected_game();
    assert!(session.handle_input(ConsoleInput::Confirm));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.selected_game(), selected_before);
}

#[test]
fn screensaver_activates_during_gameplay_plays_disco_audio_respecting_volume_and_restores_game() {
    let mut session = ConsoleSession::new();
    assert!(session.handle_input(ConsoleInput::Confirm));
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));

    let _ = session.tick(10_000);
    assert!(session.tick(10_000 + SCREENSAVER_IDLE_MS));
    assert!(session.is_screensaver_active());

    // Disco screensaver audio must be audible at default volume.
    let mut audio = [[0i16; 2]; 256];
    session.mix_stereo_i16(&mut audio);
    assert!(
        audio.iter().any(|&[l, r]| l != 0 || r != 0),
        "screensaver must emit disco audio when console volume is non-zero"
    );

    // Muting console master volume silences the screensaver cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // Waking up returns seamlessly to the exact running game.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_RIGHT)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
}

#[test]
fn screensaver_renders_black_sky_animated_retro_dancers_and_multicolor_fireworks_with_audio() {
    let mut session = ConsoleSession::new();
    let _ = session.tick(0);
    let mut now = SCREENSAVER_IDLE_MS;
    assert!(session.tick(now));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let (hash_start, bg0) = render_checksum(&session, w, h);
    assert_eq!(
        bg0,
        Color::rgb(0, 0, 0),
        "screensaver background must be pure black"
    );

    let mut sky_colors = BTreeSet::new();
    let mut dance_floor_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..70u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 5 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);
            assert_eq!(fb.get_pixel(0, 0), Color::rgb(0, 0, 0));

            for y in (24..180).step_by(2) {
                for x in (16..280).step_by(2) {
                    let raw = fb.get_pixel(x, y).raw() & 0x00FF_FFFF;
                    if raw != 0 {
                        sky_colors.insert(raw);
                    }
                }
                for x in (360..624).step_by(2) {
                    let raw = fb.get_pixel(x, y).raw() & 0x00FF_FFFF;
                    if raw != 0 {
                        sky_colors.insert(raw);
                    }
                }
            }

            let (dancer_hash, dancer_lit) =
                region_stats(&session, w, h, Rect::new(64, 240, 512, 110));
            assert!(
                dancer_lit > 2_000,
                "retro disco dancers and floor must be clearly rendered"
            );
            dance_floor_hashes.insert(dancer_hash);
        }
    }

    assert!(
        sky_colors.len() >= 6,
        "exploding fireworks must display multiple vivid colors (saw {})",
        sky_colors.len()
    );
    assert!(
        dance_floor_hashes.len() >= 3,
        "retro disco dancers must animate across multiple distinct poses"
    );
    assert!(
        max_pcm_peak > 2_000,
        "disco music & firework bangs must produce clearly audible PCM output"
    );

    let (hash_end, bg_end) = render_checksum(&session, w, h);
    assert_eq!(bg_end, Color::rgb(0, 0, 0));
    assert_ne!(hash_start, hash_end);

    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);
    assert_eq!(fb_720p.get_pixel(0, 0), Color::rgb(0, 0, 0));
}

#[test]
fn screensaver_can_be_started_manually_from_launcher_and_game_menus_without_release_dismiss() {
    let mut session = ConsoleSession::new();
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    // Confirm SCREENSAVER via gamepad B3: closes menu and starts screensaver immediately.
    assert!(tap(&mut session, PAD_CONFIRM));
    assert_eq!(session.modal(), ConsoleModal::None);
    assert!(session.is_screensaver_active());
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 (falling edge to PAD_IDLE) must NOT dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    // Simulation ticks advance frames cleanly right after manual activation.
    assert!(session.tick(5_000));
    assert!(session.tick(5_000 + SCREENSAVER_FRAME_MS));

    // A fresh button press wakes back to the Launcher without launching a game.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
    assert_eq!(session.modal(), ConsoleModal::None);

    // Also works from the in-game menu and returns to the active game on wake.
    session.launch_selected();
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_RIGHT)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Playing(GameId::BadgerMaze));
}
