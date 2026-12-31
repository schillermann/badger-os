//! Zero-framebuffer-RAM procedural SNES-style 2D scenes ([`MediaSurfaceSource`]) for
//! [`BomberBadgerSession`].

mod arena;
mod hud;
mod palette;
mod roster;
mod sprites;
mod victory;

use badger_compositor::{Color, GameHud, MediaSurfaceSource};

use crate::arena::{SURFACE_HEIGHT, SURFACE_WIDTH};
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
        if surface_id != BOMBER_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BORDER_DARK;
        }
        match self.phase() {
            GamePhase::MatchOver { winner, anim_ms } => {
                VictoryScene::new(self, winner, anim_ms).pixel(x, y)
            }
            _ => ArenaScene::new(self).pixel(x, y),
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
