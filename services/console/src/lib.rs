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
pub mod layout;
pub mod render;
pub mod session;

pub use catalog::{
    BuiltinCoverArt, GameId, GameMetadata, GamePreviewReel, BADGER_MAZE_COVER_ID,
    BOMBER_BADGER_COVER_ID, COVER_HEIGHT, COVER_WIDTH, SCREENSHOT_COUNT,
};
pub use layout::{ConsoleLayout, ScreenshotPlacement, TilePlacement, MAX_VISIBLE_TILES};
pub use render::ConsoleCompositor;
pub use session::{ConsoleInput, ConsoleMode, ConsoleSession};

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
    fn layout_keeps_tiles_and_screenshots_within_tv_bounds_at_720p_and_360p() {
        for (w, h) in [(640u32, 360u32), (960, 540), (1280, 720)] {
            let layout = ConsoleLayout::for_screen(w, h);
            for i in 0..GameId::ALL.len() {
                let tile = layout.tile_placement(i, GameId::ALL.len(), 0);
                assert!(tile.outer().right() <= w);
                assert!(tile.outer().bottom() <= h);
                assert!(!tile.cover().is_empty());
            }
            for shot in layout.screenshot_placements() {
                assert!(shot.card().right() <= w);
                assert!(shot.card().bottom() <= h);
                assert!(!shot.image().is_empty());
            }
        }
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
}
