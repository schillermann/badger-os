//! Zero-framebuffer-RAM procedural SNES-style 2D scenes ([`MediaSurfaceSource`]) for
//! [`BomberBadgerSession`].

mod arena;
mod hud;
mod palette;
mod roster;
mod sprites;
mod victory;

use badger_compositor::{Color, GameHud, MediaSurfaceSource};

use crate::engine::{BomberBadgerSession, GamePhase};

use self::arena::ArenaScene;
use self::hud::BomberHud;
use self::palette::BORDER_DARK;
use self::roster::RosterCard;
use self::victory::VictoryScene;

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BOMB"`).
pub const BOMBER_BADGER_SURFACE_ID: u32 = 0x424F_4D42;
/// Secondary right-sidebar [`badger_compositor::UiNode::MediaSurface`] ID (`"BORS"`) showing all
/// 4 players with their Bomber Badger figures and win counters on Desktop.
pub const BOMBER_ROSTER_SURFACE_ID: u32 = 0x424F_5253;
/// Logical width of the Desktop right-sidebar player figure roster surface.
pub const ROSTER_SURFACE_WIDTH: u32 = 160;
/// Logical height of the Desktop right-sidebar player figure roster surface (4 × 26 px).
pub const ROSTER_SURFACE_HEIGHT: u32 = 104;

impl MediaSurfaceSource for BomberBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id == BOMBER_ROSTER_SURFACE_ID {
            return RosterCard::new(self).pixel(x, y);
        }
        if surface_id != BOMBER_BADGER_SURFACE_ID
            || x >= self.surface_width()
            || y >= self.surface_height()
        {
            return BORDER_DARK;
        }
        match self.phase() {
            GamePhase::MatchOver { winner, anim_ms } => {
                VictoryScene::new(self, winner, anim_ms).pixel(x, y)
            }
            _ => ArenaScene::new(self).pixel(x, y),
        }
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id == BOMBER_ROSTER_SURFACE_ID {
            let roster = RosterCard::new(self);
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = roster.pixel(x_start.saturating_add(i as u32), y);
            }
            return;
        }
        let sw = self.surface_width();
        let sh = self.surface_height();
        if surface_id != BOMBER_BADGER_SURFACE_ID || y >= sh {
            out.fill(BORDER_DARK);
            return;
        }
        let valid_len = (sw.saturating_sub(x_start) as usize).min(out.len());
        if valid_len < out.len() {
            out[valid_len..].fill(BORDER_DARK);
        }
        if valid_len == 0 {
            return;
        }
        let row_out = &mut out[..valid_len];
        match self.phase() {
            GamePhase::MatchOver { winner, anim_ms } => {
                let scene = VictoryScene::new(self, winner, anim_ms);
                for (i, slot) in row_out.iter_mut().enumerate() {
                    *slot = scene.pixel(x_start.saturating_add(i as u32), y);
                }
            }
            _ => ArenaScene::new(self).sample_row(x_start, y, row_out),
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id == BOMBER_BADGER_SURFACE_ID {
            Some(BomberHud::new(self).snapshot())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::ArenaDesign;

    #[test]
    fn sample_row_matches_pixel_sample_bit_for_bit() {
        let designs = [
            ArenaDesign::NormalZone,
            ArenaDesign::TunnelZone,
            ArenaDesign::FlowerZone,
            ArenaDesign::LightZone,
            ArenaDesign::BombZone,
        ];
        let mut row_buf = [Color::TRANSPARENT; 512];

        for design in designs {
            let mut game = BomberBadgerSession::new();
            game.select_arena_design(design);
            // Advance simulation so players move, bombs drop, moving bombs & lawnmowers spawn.
            for _ in 0..80 {
                game.step_once();
            }
            let sw = game.surface_width() as usize;
            let sh = game.surface_height();
            for y in 0..sh {
                game.sample_row(BOMBER_BADGER_SURFACE_ID, 0, y, &mut row_buf[..sw]);
                for (x, &actual) in row_buf.iter().enumerate().take(sw) {
                    let expected = game.sample(BOMBER_BADGER_SURFACE_ID, x as u32, y);
                    assert_eq!(actual, expected, "mismatch on {design:?} at ({x}, {y})");
                }
            }
            // Also verify partial/clipped scanline offset and out-of-bounds padding.
            let mut clip_buf = [Color::TRANSPARENT; 32];
            game.sample_row(
                BOMBER_BADGER_SURFACE_ID,
                game.surface_width() - 16,
                10,
                &mut clip_buf,
            );
            for (i, &actual) in clip_buf.iter().enumerate() {
                let x = game.surface_width() - 16 + i as u32;
                let expected = game.sample(BOMBER_BADGER_SURFACE_ID, x, 10);
                assert_eq!(actual, expected, "clipped mismatch on {design:?} at {x}");
            }
        }
    }
}
