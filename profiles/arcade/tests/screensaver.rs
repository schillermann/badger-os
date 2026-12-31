mod common;

use std::collections::BTreeSet;

use badger_abi::{AudioSource, AudioVolume};
use badger_compositor::{Color, Framebuffer, Rect, SliceFramebuffer};
use badger_console::{
    ConsoleCompositor, ConsoleInput, ConsoleModal, ConsoleMode, ConsoleSession, GameId,
    RenderDirty, ScreensaverKind, SCREENSAVER_ALTERNATE_FRAMES, SCREENSAVER_FRAME_MS,
    SCREENSAVER_IDLE_MS,
};

use common::{
    region_stats, render_checksum, tap, PAD_CONFIRM, PAD_DOWN, PAD_IDLE, PAD_LEFT, PAD_RIGHT,
    PAD_SELECT,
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

    // Also works from the in-game menu (Select -> Game Menu) and returns to the active game on wake.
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

#[test]
fn miami_sunset_screensaver_selectable_in_menu_animates_hair_action_and_plays_relaxing_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> DISCO -> MIAMI and verify modal redraw.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });
    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_disco_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(menu_auto_crc, menu_disco_crc);

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_miami_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_disco_crc, menu_miami_crc,
        "cycling screensaver theme in menu must visibly update the SCREENSAVER button"
    );

    // Cycling left steps back to DISCO, then right selects MIAMI again.
    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);

    // Start Miami Sunset Convertible screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 5_000u64;
    let mut sunset_colors = BTreeSet::new();
    let mut hair_car_hashes = BTreeSet::new();
    let mut background_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            // Sample Miami sunset sky + horizon colors.
            for y in (8..170).step_by(6) {
                for x in (16..624).step_by(12) {
                    sunset_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Track animation in the convertible + wind-blown hair region (virtual x=90..190, y=126..166).
            let (car_hash, car_lit) = region_stats(&session, w, h, Rect::new(180, 252, 200, 80));
            assert!(
                car_lit > 2_000,
                "convertible and driver with flowing hair must be rendered clearly"
            );
            hair_car_hashes.insert(car_hash);

            // Track animation in the ocean + sky background action region.
            let (bg_hash, _) = region_stats(&session, w, h, Rect::new(40, 32, 560, 200));
            background_hashes.insert(bg_hash);
        }
    }

    assert!(
        sunset_colors.len() >= 10,
        "Miami sunset scene must render rich multi-band sunset colors (saw {})",
        sunset_colors.len()
    );
    assert!(
        hair_car_hashes.len() >= 6,
        "wind-blown hair, wheels, and convertible must animate smoothly across frames"
    );
    assert!(
        background_hashes.len() >= 8,
        "ocean & sky background action must animate continuously"
    );
    assert!(
        max_pcm_peak > 800,
        "relaxing Miami sunset chillwave & ocean audio must be audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Miami audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn auto_screensaver_mode_rotates_across_all_themes() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);
    assert_eq!(session.active_screensaver_scene(), None);

    let _ = session.tick(0);
    let mut now = SCREENSAVER_IDLE_MS;
    assert!(session.tick(now));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Disco)
    );

    // After SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Miami.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Miami)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Dj.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Dj)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Midnight.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Midnight)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Ukulele.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Ukulele)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Tokyo.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Tokyo)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Circus.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Circus)
    );

    // After another SCREENSAVER_ALTERNATE_FRAMES (3 minutes), Auto switches seamlessly to Kirmes.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );

    // And wraps cleanly back to Disco.
    for _ in 0..SCREENSAVER_ALTERNATE_FRAMES {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
    }
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Disco)
    );
}

#[test]
fn dj_party_screensaver_selectable_in_menu_animates_dj_crowd_and_plays_party_songs() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> DISCO -> MIAMI -> DJ.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);
    let (menu_miami_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Dj);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_dj_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_miami_crc, menu_dj_crc,
        "cycling to DJ in menu must visibly update the SCREENSAVER button"
    );

    // Start Rooftop Festival DJ Party screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Dj)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 8_000u64;
    let mut club_colors = BTreeSet::new();
    let mut dj_booth_hashes = BTreeSet::new();
    let mut crowd_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..340).step_by(8) {
                for x in (16..624).step_by(12) {
                    club_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Track animation in the DJ & neon booth region (virtual x=100..220, y=64..132).
            let (booth_hash, booth_lit) =
                region_stats(&session, w, h, Rect::new(200, 128, 240, 136));
            assert!(
                booth_lit > 3_000,
                "DJ and neon booth must be rendered clearly in the center stage"
            );
            dj_booth_hashes.insert(booth_hash);

            // Track animation in the dancing crowd & glowsticks foreground (virtual y=126..180).
            let (crowd_hash, crowd_lit) =
                region_stats(&session, w, h, Rect::new(16, 252, 608, 108));
            assert!(
                crowd_lit > 2_000,
                "dancing party crowd must be rendered clearly in front of the DJ"
            );
            crowd_hashes.insert(crowd_hash);
        }
    }

    assert!(
        club_colors.len() >= 12,
        "rooftop DJ festival scene must render rich neon club colors (saw {})",
        club_colors.len()
    );
    assert!(
        dj_booth_hashes.len() >= 6,
        "DJ poses, spinning turntables, and LED booth must animate smoothly"
    );
    assert!(
        crowd_hashes.len() >= 5,
        "dancing crowd and glowing glowsticks must animate on the beat"
    );
    assert!(
        max_pcm_peak > 1_500,
        "DJ party songs must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences DJ party audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn ukulele_beach_screensaver_selectable_in_menu_animates_plump_player_and_plays_ukulele_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> DISCO -> MIAMI -> DJ -> MIDNIGHT -> UKULELE.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Dj);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Midnight);
    let (menu_midnight_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Ukulele);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_ukulele_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_midnight_crc, menu_ukulele_crc,
        "cycling to UKULELE in menu must visibly update the SCREENSAVER button"
    );

    // Start Hawaiian Ukulele Beach screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Ukulele)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 15_000u64;
    let mut beach_colors = BTreeSet::new();
    let mut player_hashes = BTreeSet::new();
    let mut sky_ocean_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    beach_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Center plump ukulele player + wooden ukulele + floating notes region (virtual x=110..210, y=72..172).
            let (player_hash, player_lit) =
                region_stats(&session, w, h, Rect::new(220, 144, 200, 200));
            assert!(
                player_lit > 6_000,
                "plump ukulele player in floral aloha shirt must be clearly rendered in center foreground"
            );
            player_hashes.insert(player_hash);

            // Sunset sky, rainbow, ocean shimmer, and swaying palms region.
            let (bg_hash, _) = region_stats(&session, w, h, Rect::new(16, 20, 608, 220));
            sky_ocean_hashes.insert(bg_hash);
        }
    }

    assert!(
        beach_colors.len() >= 14,
        "Hawaiian Ukulele sunset beach scene must render rich tropical colors (saw {})",
        beach_colors.len()
    );
    assert!(
        player_hashes.len() >= 6,
        "ukulele strumming hand, swaying belly, singing face, and floating notes must animate smoothly"
    );
    assert!(
        sky_ocean_hashes.len() >= 6,
        "sunset lagoon shimmer, swaying palms, and tropical background events must animate"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Hawaiian ukulele strumming & surf audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Ukulele audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn midnight_party_screensaver_selectable_in_menu_renders_3d_nyc_rooftop_and_siren_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> DISCO -> MIAMI -> DJ -> MIDNIGHT.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Dj);
    let (menu_dj_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Midnight);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_midnight_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_dj_crc, menu_midnight_crc,
        "cycling to MIDNIGHT in menu must visibly update the SCREENSAVER button"
    );

    // Start NYC Midnight Party screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Midnight)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 12_000u64;
    let mut scene_colors = BTreeSet::new();
    let mut skyline_hashes = BTreeSet::new();
    let mut rooftop_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..90u32 {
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

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    scene_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Manhattan skyline + street-canyon emergency reflections region (virtual y=20..104).
            let (sky_hash, sky_lit) = region_stats(&session, w, h, Rect::new(24, 40, 592, 168));
            assert!(
                sky_lit > 4_000,
                "Manhattan skyline & night sky must be clearly rendered"
            );
            skyline_hashes.insert(sky_hash);

            // 3D rooftop terrace + high-society guests + champagne bar region (virtual y=104..180).
            let (roof_hash, roof_lit) = region_stats(&session, w, h, Rect::new(24, 208, 592, 152));
            assert!(
                roof_lit > 4_000,
                "3D skyscraper rooftop & high-society party must be clearly rendered"
            );
            rooftop_hashes.insert(roof_hash);
        }
    }

    assert!(
        scene_colors.len() >= 14,
        "NYC Midnight Party scene must render rich Art-Deco & high-society palette (saw {})",
        scene_colors.len()
    );
    assert!(
        skyline_hashes.len() >= 6,
        "Manhattan skyline, beacons, searchlights, and street emergency glow must animate"
    );
    assert!(
        rooftop_hashes.len() >= 6,
        "high-society rooftop guests, bartender, and jazz saxophonist must animate"
    );
    assert!(
        max_pcm_peak > 900,
        "midnight jazz lounge & distant NYC sirens must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Midnight Party audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn tokyo_rain_ramen_screensaver_selectable_in_menu_animates_stall_and_plays_lofi_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> DISCO -> MIAMI -> DJ -> MIDNIGHT -> UKULELE -> TOKYO.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Disco);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Miami);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Dj);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Midnight);
    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Ukulele);
    let (menu_ukulele_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Tokyo);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_tokyo_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_ukulele_crc, menu_tokyo_crc,
        "cycling to TOKYO in menu must visibly update the SCREENSAVER button"
    );

    // Start Tokyo Rain & Neon Ramen Stand screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Tokyo)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 21_000u64;
    let mut scene_colors = BTreeSet::new();
    let mut stall_hashes = BTreeSet::new();
    let mut alley_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    scene_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Center wooden ramen yatai stall, chef, lanterns, and rising steam (virtual x=80..240, y=66..148).
            let (stall_hash, stall_lit) =
                region_stats(&session, w, h, Rect::new(160, 132, 320, 164));
            assert!(
                stall_lit > 10_000,
                "warm neon ramen stall must be clearly rendered in center foreground"
            );
            stall_hashes.insert(stall_hash);

            // Elevated viaduct, skyline, wet neon reflections, and rain streaks region.
            let (alley_hash, _) = region_stats(&session, w, h, Rect::new(16, 20, 608, 320));
            alley_hashes.insert(alley_hash);
        }
    }

    assert!(
        scene_colors.len() >= 14,
        "Tokyo Rain & Neon Ramen Stand must render rich neon & warm lantern palette (saw {})",
        scene_colors.len()
    );
    assert!(
        stall_hashes.len() >= 6,
        "ramen chef, swaying lanterns, noren curtains, and rising steam must animate smoothly"
    );
    assert!(
        alley_hashes.len() >= 6,
        "Tokyo rain streaks, elevated train, wet neon reflections, and puddle ripples must animate"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Tokyo Lo-Fi Rhodes & rain audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Tokyo audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn circus_screensaver_selectable_in_menu_renders_manege_cheering_crowd_and_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle AUTO -> ... -> TOKYO -> CIRCUS.
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    for _ in 0..6 {
        assert!(tap(&mut session, PAD_RIGHT));
    }
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Tokyo);
    let (menu_tokyo_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_RIGHT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Circus);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_circus_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_tokyo_crc, menu_circus_crc,
        "cycling to CIRCUS in menu must visibly update the SCREENSAVER button"
    );

    // Start Big-Top Circus screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Circus)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 21_000u64;
    let mut circus_colors = BTreeSet::new();
    let mut crowd_hashes = BTreeSet::new();
    let mut manege_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    circus_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Tiered amphitheater grandstands & cheering spectators region (virtual y=56..112).
            let (crowd_hash, crowd_lit) =
                region_stats(&session, w, h, Rect::new(20, 112, 600, 112));
            assert!(
                crowd_lit > 10_000,
                "tiered grandstands and enthusiastic spectators must be richly rendered"
            );
            crowd_hashes.insert(crowd_hash);

            // Oval sawdust circus ring (Manege) & performers region (virtual y=108..178).
            let (manege_hash, manege_lit) =
                region_stats(&session, w, h, Rect::new(24, 216, 592, 140));
            assert!(
                manege_lit > 15_000,
                "oval sawdust circus Manege and ring performers must be clearly rendered"
            );
            manege_hashes.insert(manege_hash);
        }
    }

    assert!(
        circus_colors.len() >= 14,
        "Big-Top Circus scene must render rich festive red/ivory/gold/crowd colors (saw {})",
        circus_colors.len()
    );
    assert!(
        crowd_hashes.len() >= 6,
        "cheering spectators, La-Ola wave, balloons, and cheer bursts must animate smoothly"
    );
    assert!(
        manege_hashes.len() >= 6,
        "Manege spotlights, Ringmaster, and rotating circus acts must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Circus calliope march & crowd applause audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Circus audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}

#[test]
fn kirmes_funfair_screensaver_selectable_in_menu_animates_rides_and_plays_organ_audio() {
    let mut session = ConsoleSession::new();
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Auto);

    // Open menu, focus SCREENSAVER (index 3), cycle left once (wraps AUTO -> KIRMES).
    assert!(tap(&mut session, PAD_SELECT));
    for _ in 0..3 {
        assert!(tap(&mut session, PAD_DOWN));
    }
    assert_eq!(session.modal(), ConsoleModal::Menu { selected: 3 });

    let (menu_auto_crc, _) = render_checksum(&session, 640, 360);
    let _ = session.take_render_dirty();

    assert!(tap(&mut session, PAD_LEFT));
    assert_eq!(session.screensaver_kind(), ScreensaverKind::Kirmes);
    assert_eq!(session.take_render_dirty(), RenderDirty::Modal);
    let (menu_kirmes_crc, _) = render_checksum(&session, 640, 360);
    assert_ne!(
        menu_auto_crc, menu_kirmes_crc,
        "cycling to KIRMES in menu must visibly update the SCREENSAVER button"
    );

    // Start Kirmes Funfair screensaver via Confirm (B3).
    assert!(tap(&mut session, PAD_CONFIRM));
    assert!(session.is_screensaver_active());
    assert_eq!(
        session.active_screensaver_scene(),
        Some(ScreensaverKind::Kirmes)
    );
    assert_eq!(session.modal(), ConsoleModal::None);
    assert_eq!(session.take_render_dirty(), RenderDirty::Full);

    // Releasing B3 must not dismiss the screensaver.
    assert!(!session.handle_input(ConsoleInput::Gamepad(PAD_IDLE)));
    assert!(session.is_screensaver_active());

    let (w, h) = (640u32, 360u32);
    let mut now = 27_000u64;
    let mut kirmes_colors = BTreeSet::new();
    let mut rides_hashes = BTreeSet::new();
    let mut midway_hashes = BTreeSet::new();
    let mut max_pcm_peak = 0u16;
    let mut pcm = [[0i16; 2]; 256];

    for step in 0..80u32 {
        now += SCREENSAVER_FRAME_MS;
        assert!(session.tick(now));
        session.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        max_pcm_peak = max_pcm_peak.max(peak);

        if step % 4 == 0 {
            let mut pixels = vec![0u32; (w * h) as usize];
            let mut fb = SliceFramebuffer::new(&mut pixels, w, h).expect("valid framebuffer");
            ConsoleCompositor::new().render(&session, &mut fb);

            for y in (12..348).step_by(8) {
                for x in (16..624).step_by(12) {
                    kirmes_colors.insert(fb.get_pixel(x, y).raw() & 0x00FF_FFFF);
                }
            }

            // Upper fairground rides region (Ferris wheel, carousel, drop tower, spotlights).
            let (rides_hash, rides_lit) =
                region_stats(&session, w, h, Rect::new(24, 36, 592, 180));
            assert!(
                rides_lit > 12_000,
                "illuminated Ferris wheel, carousel, and drop tower must be richly rendered"
            );
            rides_hashes.insert(rides_hash);

            // Midway stalls, grill steam, and strolling visitors region.
            let (midway_hash, midway_lit) =
                region_stats(&session, w, h, Rect::new(20, 220, 600, 132));
            assert!(
                midway_lit > 12_000,
                "Kirmes midway stalls and cobblestone promenade must be clearly rendered"
            );
            midway_hashes.insert(midway_hash);
        }
    }

    assert!(
        kirmes_colors.len() >= 14,
        "Kirmes Funfair scene must render rich neon/fairground colors (saw {})",
        kirmes_colors.len()
    );
    assert!(
        rides_hashes.len() >= 6,
        "Ferris wheel, carousel horses, drop tower, and spotlights must animate smoothly"
    );
    assert!(
        midway_hashes.len() >= 6,
        "Kirmes midway stalls, grill steam, and strolling visitors must animate smoothly"
    );
    assert!(
        max_pcm_peak > 1_200,
        "Kirmes fairground organ audio must be clearly audible (peak={max_pcm_peak})"
    );

    // Muting console master volume silences Kirmes audio cleanly.
    session.restore_audio_volume(AudioVolume::MUTED);
    let mut muted = [[1i16, -1i16]; 64];
    session.mix_stereo_i16(&mut muted);
    assert!(muted.iter().all(|&frame| frame == [0, 0]));

    // 720p full-frame rendering succeeds cleanly.
    let mut pixels_720p = vec![0u32; 1280 * 720];
    let mut fb_720p = SliceFramebuffer::new(&mut pixels_720p, 1280, 720).expect("720p fb");
    ConsoleCompositor::new().render_dirty(&session, RenderDirty::Full, &mut fb_720p);

    // Waking up returns cleanly to the launcher.
    assert!(session.handle_input(ConsoleInput::Gamepad(PAD_CONFIRM)));
    assert!(!session.is_screensaver_active());
    assert_eq!(session.mode(), ConsoleMode::Launcher);
}
