//! Desktop right-sidebar player figure roster card (`BOMBER_ROSTER_SURFACE_ID`, 160×104).

use badger_compositor::Color;

use crate::engine::BomberBadgerSession;

use super::hud::MatchStandings;
use super::palette::{
    player_outfit, ACCENT_GOLD, PIP_EMPTY, PIP_GOLD_BORDER, ROSTER_BG, ROSTER_BORDER, ROSTER_ROW_HI,
};
use super::sprites::{BomberSprite, Stride};
use super::{ROSTER_SURFACE_HEIGHT, ROSTER_SURFACE_WIDTH};

/// Right-sidebar card showing all 4 players with their Bomber Badger figure, accent stripe, and win pips.
#[derive(Clone, Copy)]
pub(crate) struct RosterCard<'a> {
    session: &'a BomberBadgerSession,
}

impl<'a> RosterCard<'a> {
    const ROW_HEIGHT: u32 = ROSTER_SURFACE_HEIGHT / 4; // 26 px per player
    const FIGURE_CENTER_X: i32 = 18;
    const FIGURE_CENTER_Y: i32 = 13;

    #[must_use]
    pub(crate) const fn new(session: &'a BomberBadgerSession) -> Self {
        Self { session }
    }

    #[must_use]
    pub(crate) fn pixel(self, x: u32, y: u32) -> Color {
        if x >= ROSTER_SURFACE_WIDTH || y >= ROSTER_SURFACE_HEIGHT {
            return ROSTER_BG;
        }
        if x == 0 || y == 0 || x == ROSTER_SURFACE_WIDTH - 1 || y == ROSTER_SURFACE_HEIGHT - 1 {
            return ROSTER_BORDER;
        }

        let idx = ((y / Self::ROW_HEIGHT) as usize).min(3);
        let ly = y % Self::ROW_HEIGHT;
        if ly == Self::ROW_HEIGHT - 1 && idx < 3 {
            return ROSTER_BORDER;
        }

        let outfit = player_outfit(idx);
        // Left accent stripe in player's accent color.
        if (2..=4).contains(&x) && (3..Self::ROW_HEIGHT - 3).contains(&ly) {
            return outfit.accent();
        }

        let standings = MatchStandings::new(self.session);
        let figure_outfit = if standings.is_active(idx) {
            outfit
        } else {
            outfit.dimmed()
        };
        if let Some(color) = BomberSprite::new(figure_outfit, Stride::Idle).color_at(
            (x as i32) - Self::FIGURE_CENTER_X,
            (ly as i32) - Self::FIGURE_CENTER_Y,
        ) {
            return color;
        }

        let pips = WinPipRow::new(standings.wins(idx), standings.target_wins());
        if let Some(color) = pips.color_at(x, ly) {
            return color;
        }

        if standings.is_highlighted(idx) {
            ROSTER_ROW_HI
        } else {
            ROSTER_BG
        }
    }
}

#[derive(Clone, Copy)]
struct WinPipRow {
    wins: u8,
    target: u8,
}

impl WinPipRow {
    const X0: u32 = 34;
    const Y0: u32 = 8;
    const SIZE: u32 = 10;
    const STEP: u32 = 13;

    #[must_use]
    const fn new(wins: u8, target: u8) -> Self {
        Self { wins, target }
    }

    #[must_use]
    const fn color_at(self, x: u32, ly: u32) -> Option<Color> {
        if ly < Self::Y0 || ly >= Self::Y0 + Self::SIZE || x < Self::X0 {
            return None;
        }
        let rel = x - Self::X0;
        let pip_idx = (rel / Self::STEP) as u8;
        let in_pip_x = rel % Self::STEP;
        if pip_idx >= self.target || in_pip_x >= Self::SIZE {
            return None;
        }
        let filled = pip_idx < self.wins;
        let border = in_pip_x == 0
            || in_pip_x == Self::SIZE - 1
            || ly == Self::Y0
            || ly == Self::Y0 + Self::SIZE - 1;
        Some(if filled {
            if border {
                PIP_GOLD_BORDER
            } else {
                ACCENT_GOLD
            }
        } else if border {
            ROSTER_BORDER
        } else {
            PIP_EMPTY
        })
    }
}
