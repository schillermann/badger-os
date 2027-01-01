//! Zero-framebuffer-RAM, fast scanline SNES 16-bit surface ([`MediaSurfaceSource`]) for
//! [`SuperBadgerSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

mod hero_sprite;
mod hud_text;
mod level;
mod overworld;
mod sprites;

use badger_compositor::{Color, MediaSurfaceSource};

use crate::engine::{GamePhase, SuperBadgerSession};
use crate::level::{SURFACE_HEIGHT, SURFACE_WIDTH};

use self::hero_sprite::BadgerHeroSprite;
use self::hud_text::{
    CenteredBanner, FixedText, GameOverScreen, HudBar, StageIntroScreen, TitleOverlay,
};
use self::level::{CourseTiles, LiftPlatform, ParallaxBackdrop};
use self::overworld::OverworldMap;
use self::sprites::{EnemySprite, FireballSprite, ParticleSprite, PowerUpSprite};

/// Stable [`MediaSurfaceSource`] surface identifier for Super Badger (`"SBDG"`).
pub const SUPER_BADGER_SURFACE_ID: u32 = 0x5342_4447;

pub(super) const BLACK: Color = Color::rgb(0x08, 0x0A, 0x10);
pub(super) const WHITE: Color = Color::rgb(0xFC, 0xFC, 0xFC);
pub(super) const GOLD_HI: Color = Color::rgb(0xFF, 0xF4, 0x84);
pub(super) const GOLD_MID: Color = Color::rgb(0xFF, 0xC8, 0x20);
pub(super) const GOLD_DARK: Color = Color::rgb(0xB8, 0x6C, 0x10);

impl MediaSurfaceSource for SuperBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != SUPER_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BLACK;
        }
        let mut px = [BLACK; 1];
        SuperBadgerFrame::new(self).project_scanline(x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != SUPER_BADGER_SURFACE_ID || y >= SURFACE_HEIGHT {
            out.fill(BLACK);
            return;
        }
        let valid_len = (SURFACE_WIDTH.saturating_sub(x_start) as usize).min(out.len());
        if valid_len < out.len() {
            out[valid_len..].fill(BLACK);
        }
        if valid_len == 0 {
            return;
        }
        SuperBadgerFrame::new(self).project_scanline(x_start, y, &mut out[..valid_len]);
    }
}

/// Immutable scanline frame view over a [`SuperBadgerSession`].
#[derive(Clone, Copy)]
struct SuperBadgerFrame<'a> {
    session: &'a SuperBadgerSession,
}

impl<'a> SuperBadgerFrame<'a> {
    const fn new(session: &'a SuperBadgerSession) -> Self {
        Self { session }
    }

    fn project_scanline(&self, x_start: u32, y: u32, out: &mut [Color]) {
        // Full-screen Overworld Map, StageIntro, and GameOver views.
        if let GamePhase::WorldMap = self.session.phase() {
            OverworldMap::new(self.session).project_row(x_start, y, out);
            return;
        }
        if let GamePhase::StageIntro { .. } = self.session.phase() {
            StageIntroScreen::new(self.session).project_row(x_start, y, out);
            return;
        }
        if let GamePhase::GameOver { .. } = self.session.phase() {
            GameOverScreen.project_row(x_start, y, out);
            return;
        }

        let theme = self.session.stage().theme();
        let cam_x = self.session.camera_x_px();
        let cam_y = self.session.camera_y_px();
        let world_y = (y as i32) + cam_y;
        let tick = self.session.tick_count();

        // 1. Parallax SNES sky, clouds/crystals/arches, and SMW spotted hills.
        ParallaxBackdrop::new(theme, cam_x, tick).project_row(x_start, y, out);

        // 2. Visible course tiles on this scanline.
        CourseTiles::new(self.session, theme, cam_x, tick).project_row(x_start, world_y, out);

        // 3. Moving platforms intersecting this scanline.
        for plat in self.session.platforms() {
            if plat.active {
                LiftPlatform::new(*plat).project_row(cam_x, x_start, world_y, out);
            }
        }

        // 4. Power-ups intersecting this scanline.
        for item in self.session.powerups() {
            if item.active {
                PowerUpSprite::new(*item, tick).project_row(cam_x, x_start, world_y, out);
            }
        }

        // 5. Enemies intersecting this scanline.
        for enemy in self.session.enemies() {
            if enemy.active {
                EnemySprite::new(*enemy, tick).project_row(cam_x, x_start, world_y, out);
            }
        }

        // 6. Super Badger hero! (Hide during Title screen so backdrop stays clean, blink on hurt)
        if !matches!(self.session.phase(), GamePhase::Title) {
            let p = self.session.player();
            let blink_hide = p.hurt_invuln_ticks > 0 && ((p.hurt_invuln_ticks / 2) & 1) == 1;
            if !blink_hide {
                BadgerHeroSprite::new(*p, tick).project_row(cam_x, x_start, world_y, out);
            }
        }

        // 7. Fireballs & particles.
        for fb in self.session.fireballs() {
            if fb.active {
                FireballSprite::new(*fb, tick).project_row(cam_x, x_start, world_y, out);
            }
        }
        for part in self.session.particles() {
            if part.active {
                ParticleSprite::new(*part, tick).project_row(cam_x, x_start, world_y, out);
            }
        }

        // 8. Top SMW HUD bar OR Title / Pause / Clear / Victory overlays!
        match self.session.phase() {
            GamePhase::Title => TitleOverlay::new(tick).project_row(x_start, y, out),
            GamePhase::Paused => {
                HudBar::new(self.session).project_row(x_start, y, out);
                CenteredBanner::new("PAUSED", "PRESS START TO RESUME").project_row(x_start, y, out);
            }
            GamePhase::StageClear { bonus, .. } => {
                HudBar::new(self.session).project_row(x_start, y, out);
                let mut text = FixedText::<24>::spaces();
                text.put_str(0, "COURSE BONUS +");
                text.put_u32(14, bonus);
                CenteredBanner::new("COURSE CLEAR!", text.as_trimmed("COURSE CLEAR"))
                    .project_row(x_start, y, out);
            }
            GamePhase::Victory { .. } => {
                HudBar::new(self.session).project_row(x_start, y, out);
                CenteredBanner::new("SUPER BADGER WINS!", "ALL 4 WORLDS CLEARED - PRESS B3")
                    .project_row(x_start, y, out);
            }
            _ => {
                HudBar::new(self.session).project_row(x_start, y, out);
            }
        }
    }
}
