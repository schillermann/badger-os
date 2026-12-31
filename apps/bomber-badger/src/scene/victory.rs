//! Match-over victory scene with a 4× giant celebrating Bomber Badger over a dimmed arena.

use badger_compositor::Color;

use crate::arena::ArenaSize;
use crate::engine::{BomberBadgerSession, WINNER_SLIDE_MS};

use super::arena::ArenaScene;
use super::palette::player_outfit;
use super::sprites::{BomberSprite, Stride};

/// Match-Over celebration scene: giant winning figure sliding into center over dimmed arena.
#[derive(Clone, Copy)]
pub(crate) struct VictoryScene<'a> {
    session: &'a BomberBadgerSession,
    champion: ChampionFigure,
}

impl<'a> VictoryScene<'a> {
    #[must_use]
    pub(crate) const fn new(session: &'a BomberBadgerSession, winner_id: u8, anim_ms: u32) -> Self {
        Self {
            session,
            champion: ChampionFigure::new(
                winner_id,
                anim_ms,
                session.ticks(),
                session.arena_size(),
            ),
        }
    }

    #[must_use]
    pub(crate) fn pixel(self, x: u32, y: u32) -> Color {
        if let Some(color) = self.champion.color_at(x as i32, y as i32) {
            return color;
        }
        let bg = ArenaScene::new(self.session).pixel(x, y);
        Color::rgb(bg.red() / 3, bg.green() / 3, bg.blue() / 3)
    }
}

/// Giant 4× Bomber Badger figure sliding in from the right edge and performing a victory hop.
#[derive(Clone, Copy)]
pub(crate) struct ChampionFigure {
    winner_id: u8,
    anim_ms: u32,
    ticks: u32,
    size: ArenaSize,
}

impl ChampionFigure {
    const SCALE: i32 = 4;

    #[must_use]
    pub(crate) const fn new(winner_id: u8, anim_ms: u32, ticks: u32, size: ArenaSize) -> Self {
        Self {
            winner_id,
            anim_ms,
            ticks,
            size,
        }
    }

    /// Horizontal center pixel `x` as the figure slides smoothly from `surface_width + 44` to center.
    #[must_use]
    pub(crate) const fn center_x(self) -> i32 {
        let w = self.size.surface_width() as i32;
        let target_x = w / 2;
        let start_x = w + 44;
        let t = if self.anim_ms >= WINNER_SLIDE_MS {
            WINNER_SLIDE_MS
        } else {
            self.anim_ms
        };
        let inv = (WINNER_SLIDE_MS - t) as i32;
        let span = WINNER_SLIDE_MS as i32;
        let rem_dx = ((start_x - target_x) * inv * inv) / (span * span);
        target_x + rem_dx
    }

    #[must_use]
    pub(crate) fn color_at(self, px: i32, py: i32) -> Option<Color> {
        let cx = self.center_x();
        let arrived = self.anim_ms >= WINNER_SLIDE_MS;
        let hop = if arrived {
            match (self.ticks / 4) % 8 {
                1 | 5 => -4,
                2 | 4 => -8,
                3 => -10,
                _ => 0,
            }
        } else if (self.ticks / 3) & 1 == 0 {
            -2
        } else {
            0
        };
        let cy = (self.size.surface_height() as i32) / 2 + 12 + hop;
        let stride = if !arrived {
            if (self.ticks / 3) & 1 == 0 {
                Stride::Right
            } else {
                Stride::Left
            }
        } else if hop < -4 {
            Stride::Right
        } else {
            Stride::Idle
        };
        let sx = (px - cx).div_euclid(Self::SCALE);
        let sy = (py - cy).div_euclid(Self::SCALE);
        let outfit = player_outfit(usize::from(self.winner_id));
        BomberSprite::new(outfit, stride).color_at(sx, sy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winner_figure_slides_monotonically_from_right_to_center() {
        let size = ArenaSize::CLASSIC;
        let center_x = (size.surface_width() / 2) as i32;
        let x_start = ChampionFigure::new(0, 0, 0, size).center_x();
        let x_mid = ChampionFigure::new(0, WINNER_SLIDE_MS / 2, 0, size).center_x();
        let x_end = ChampionFigure::new(0, WINNER_SLIDE_MS, 0, size).center_x();
        let x_after = ChampionFigure::new(0, WINNER_SLIDE_MS + 500, 0, size).center_x();
        assert!(x_start > size.surface_width() as i32);
        assert!(x_start > x_mid && x_mid > center_x);
        assert_eq!(x_end, center_x);
        assert_eq!(x_after, center_x);
    }
}
