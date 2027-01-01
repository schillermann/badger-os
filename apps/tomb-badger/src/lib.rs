//! # `tomb-badger`
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float flat-shaded low-poly 3D
//! Tomb Raider 1 inspired temple adventure (**Tomb Badger**) for Badger OS:
//! - True 3D perspective flat-shaded polygon pipeline (`320×180`, exact 2×2 integer scale to
//!   `640×360` on Raspberry Pi Zero Rev 1.3) with near-plane clipping, backface culling, distance
//!   depth fog, torch flicker lighting, and a 640-byte stack scanline Z-buffer via
//!   [`badger_compositor::MediaSurfaceSource::sample_row`].
//! - Articulated low-poly 3D Badger adventurer with trailing 3rd-person camera, ground drop-shadow,
//!   classic tank controls + strafing, running leaps, ledge-grab hoisting, lever switches,
//!   spinning Golden Relics, sliding stone exit gates, and patrolling Stone Scarab guardians.
//! - 3 handcrafted temple chambers (`Sunken Atrium`, `Pillar Hall`, `Sanctuary Vault`) plus a
//!   48 kHz integer stereo temple cavern ambience & SFX synthesizer (`TombBadgerSynth`).

#![no_std]
#![forbid(unsafe_code)]

mod camera;
pub mod chamber;
pub mod engine;
pub mod math;
mod scene_cache;
pub mod sound;
mod surface;

pub use chamber::{
    ChamberId, ChamberPalette, ChamberSpec, GuardianSpawn, CELL_PIT, CELL_WALL, GRID_D, GRID_W,
    MAX_GUARDIANS, MAX_LEVERS, MAX_RELICS, MAX_TORCHES, STEP_Y_Q8,
};
pub use engine::{GamePhase, TombBadgerSession, STEP_INTERVAL_MS};
pub use math::{cos_q8, sin_q8, Vec3, Q8_ONE, SURFACE_HEIGHT, SURFACE_WIDTH};
pub use scene_cache::{SceneCache, ScreenTri, MAX_SCENE_TRIS};
pub use sound::{SoundToggle, TombBadgerSynth, TombSfx};
pub use surface::TOMB_BADGER_SURFACE_ID;

#[cfg(test)]
mod tests {
    use badger_abi::{AudioSource, LanguageTag};
    use badger_compositor::{AppInput, ArcadeGame, Color, MediaSurfaceSource, TickEffect};

    use super::*;

    #[test]
    fn session_fits_comfortably_within_stack_budget() {
        let size = core::mem::size_of::<TombBadgerSession>();
        assert!(
            size <= 4096,
            "TombBadgerSession is {size} bytes; must stay <= 4096 bytes for [Session; 3]"
        );
    }

    #[test]
    fn renders_rich_flat_shaded_3d_temple_scene_with_z_buffer() {
        let session = TombBadgerSession::new();
        assert!(
            session.scene_cache().tri_count() >= 30,
            "initial 3D temple view should project at least 30 triangles, got {}",
            session.scene_cache().tri_count()
        );

        // Render full 320x180 frame via `sample_row` and confirm multiple distinct shaded colors.
        let mut row = [Color::rgb(0, 0, 0); SURFACE_WIDTH as usize];
        let mut unique = [0u32; 16];
        let mut unique_len = 0usize;
        for y in 0..SURFACE_HEIGHT {
            session.sample_row(TOMB_BADGER_SURFACE_ID, 0, y, &mut row);
            for px in row.iter().step_by(8) {
                let raw = px.raw();
                if !unique[..unique_len].contains(&raw) && unique_len < unique.len() {
                    unique[unique_len] = raw;
                    unique_len += 1;
                }
            }
        }
        assert!(
            unique_len >= 8,
            "3D temple frame must contain rich flat-shaded geometry colors, got {unique_len}"
        );
    }

    #[test]
    fn tank_movement_turning_and_jumping_update_3d_pose() {
        let mut game = TombBadgerSession::new();
        let z0 = game.player_z_q8();
        let yaw0 = game.player_yaw();

        assert!(game.handle_input(AppInput::ArrowUp));
        for _ in 0..4 {
            assert!(game.step_tick());
        }
        assert!(
            game.player_z_q8() > z0,
            "walking forward at yaw=0 must advance +Z"
        );

        assert!(game.handle_input(AppInput::ArrowRight));
        assert!(game.step_tick());
        assert_ne!(game.player_yaw(), yaw0, "turning right must change yaw");

        let y0 = game.player_y_q8();
        assert!(game.handle_input(AppInput::Char(' ')));
        assert!(game.step_tick());
        assert!(!game.is_grounded());
        assert!(game.player_y_q8() > y0, "jump must lift player upward");
    }

    #[test]
    fn lever_pull_unlocks_gate_and_entering_portal_clears_chamber() {
        let mut game = TombBadgerSession::new();
        let spec = game.chamber().spec();
        assert!(!game.is_gate_open());

        // Move next to Chamber 1's lever and pull it with Action ('f').
        let (lx, lz) = ChamberSpec::cell_center_xz(spec.levers[0].0, spec.levers[0].1);
        let ly = spec
            .floor_y_q8(spec.levers[0].0 as i32, spec.levers[0].1 as i32)
            .unwrap();
        game.set_player_pose(lx, ly, lz, 0);
        assert!(game.handle_input(AppInput::Char('f')));
        assert!(game.step_tick());
        assert!(game.is_lever_pulled(0));
        assert!(game.is_gate_open());
        assert!(game.score() >= 250);

        // Let the stone gate finish lifting, then walk into the exit gate.
        for _ in 0..45 {
            game.step_tick();
        }
        let (gx, gz) = ChamberSpec::cell_center_xz(spec.gate.0, spec.gate.1);
        let gy = spec
            .floor_y_q8(spec.gate.0 as i32, spec.gate.1 as i32)
            .unwrap();
        game.set_player_pose(gx, gy, gz, 0);
        game.step_tick();
        assert_eq!(game.phase(), GamePhase::ChamberClear);
        assert!(game.score() >= 1_250);

        // Pressing Space advances to Chamber 2 (Pillar Hall) while preserving score.
        assert!(game.handle_input(AppInput::Char(' ')));
        assert_eq!(game.chamber(), ChamberId::PillarHall);
        assert_eq!(game.phase(), GamePhase::Playing);
        assert!(game.score() >= 1_250);
    }

    #[test]
    fn relic_spark_defeats_stone_guardian_and_emits_audio() {
        let mut game = TombBadgerSession::with_language(LanguageTag::DE);
        let (gx, gy, gz, _) = game.guardian_pose(0).expect("chamber 1 has a guardian");
        // Stand south of the guardian facing north (+Z) and fire a Relic Spark.
        game.set_player_pose(gx, gy, gz - 220, 0);
        assert!(game.handle_input(AppInput::Char('f')));
        for _ in 0..15 {
            game.step_tick();
        }
        assert!(
            game.guardian_pose(0).is_none(),
            "Relic Spark must defeat the patrolling Stone Scarab"
        );
        assert!(game.score() >= 400);

        // Verify live 48 kHz stereo PCM audio output.
        let mut pcm = [[0i16; 2]; 256];
        game.mix_stereo_i16(&mut pcm);
        assert!(
            pcm.iter().any(|&[l, r]| l != 0 || r != 0),
            "TombBadgerSynth must emit non-silent temple audio/SFX"
        );

        // Verify clock ticking advances via TickEffect::MediaOnly.
        assert_eq!(game.tick_effect(1_000), TickEffect::Idle);
        assert_eq!(game.tick_effect(1_040), TickEffect::MediaOnly);
    }
}
