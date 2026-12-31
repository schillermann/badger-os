//! Procedural SNES-style sprites for players, bombs, flames, power-ups, and crumbling bricks.

use badger_compositor::Color;

use crate::arena::{PowerUpKind, SUB_SCALE, TILE_SIZE};
use crate::entity::{Bomb, Flame, FlameKind, Player, PlayerLife};

use super::palette::{
    PlayerOutfit, BOMB_BODY, BOMB_OUTLINE, BOMB_SHINE, BRICK_DARK, BRICK_LIGHT, FLAME_CORE,
    FLAME_MID, FLAME_OUTER, FUSE_CORD, ITEM_BG_BOMB, ITEM_BG_FIRE, ITEM_BG_SPEED, ITEM_FRAME,
    ITEM_FRAME_BRIGHT, SPARK_BRIGHT, SPARK_HOT, SPRITE_OUTLINE,
};

const TILE_CENTER: i32 = (TILE_SIZE / 2) as i32;

/// Classic SNES Bomber Badger figure sprite centered at `(0, 0)`.
#[derive(Clone, Copy)]
pub(crate) struct BomberSprite {
    outfit: PlayerOutfit,
    stride: i32,
}

impl BomberSprite {
    #[must_use]
    pub(crate) const fn new(outfit: PlayerOutfit, stride: i32) -> Self {
        Self { outfit, stride }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, dx: i32, dy: i32) -> Option<Color> {
        if dx.abs() > 8 || dy.abs() > 9 {
            return None;
        }

        // Antenna bobble on top of classic Bomber Badger helmet
        if (dx - self.stride).abs() <= 1 && (-9..=-7).contains(&dy) {
            return Some(self.outfit.accent);
        }

        // Round helmet (`dy` in `-6..=0`)
        let head_dy = dy + 3;
        let head_r2 = dx * dx + head_dy * head_dy;
        if dy <= 0 && head_r2 <= 25 {
            // Visor / face window with classic two vertical black eyes
            if (-4..=-1).contains(&dy) && dx.abs() <= 3 {
                if (dx == -2 || dx == 2) && (dy == -3 || dy == -2) {
                    return Some(SPRITE_OUTLINE);
                }
                return Some(self.outfit.skin);
            }
            if head_r2 >= 18 {
                return Some(SPRITE_OUTLINE);
            }
            return Some(self.outfit.helmet);
        }

        // Torso / tunic (`dy` in `1..=5`)
        if (1..=5).contains(&dy) && dx.abs() <= 4 {
            if dx.abs() == 4 {
                return Some(SPRITE_OUTLINE);
            }
            // Belt buckle accent
            if dy == 4 {
                return Some(if dx.abs() <= 1 {
                    self.outfit.accent
                } else {
                    SPRITE_OUTLINE
                });
            }
            return Some(self.outfit.body);
        }

        // Animated boots (`dy` in `6..=8`)
        if (6..=8).contains(&dy) {
            let left_foot = (-4..=-1).contains(&dx) && dy <= 7 + self.stride.max(0);
            let right_foot = (1..=4).contains(&dx) && dy <= 7 + (-self.stride).max(0);
            if left_foot || right_foot {
                return Some(self.outfit.accent);
            }
        }

        None
    }
}

/// Arena-space player figure positioned at the player's sub-tile center.
#[derive(Clone, Copy)]
pub(crate) struct PlayerFigure<'a> {
    player: &'a Player,
    ticks: u32,
}

impl<'a> PlayerFigure<'a> {
    #[must_use]
    pub(crate) const fn new(player: &'a Player, ticks: u32) -> Self {
        Self { player, ticks }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, px: i32, py: i32) -> Option<Color> {
        match self.player.life() {
            PlayerLife::Dead => return None,
            PlayerLife::Dying { .. } if (self.ticks & 1) == 0 => return None,
            _ => {}
        }

        let center_x = (self.player.pos().x * (TILE_SIZE as i32)) / SUB_SCALE;
        let center_y = (self.player.pos().y * (TILE_SIZE as i32)) / SUB_SCALE;
        let stride = if self.player.is_moving() {
            if (self.player.walk_phase() / 3) & 1 == 0 {
                1
            } else {
                -1
            }
        } else {
            0
        };
        let outfit = PlayerOutfit::for_slot(usize::from(self.player.id()));
        BomberSprite::new(outfit, stride).color_at(px - center_x, py - center_y)
    }
}

/// Pulsing armed bomb sprite with sparking fuse inside a tile.
#[derive(Clone, Copy)]
pub(crate) struct BombSprite<'a> {
    bomb: &'a Bomb,
    ticks: u32,
}

impl<'a> BombSprite<'a> {
    #[must_use]
    pub(crate) const fn new(bomb: &'a Bomb, ticks: u32) -> Self {
        Self { bomb, ticks }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, lx: u32, ly: u32) -> Option<Color> {
        // Pulse faster as fuse nears detonation
        let pulse_period = if self.bomb.fuse_ms() < 700 { 2 } else { 5 };
        let pulse = ((self.ticks / pulse_period) & 1) as i32;
        let dx = (lx as i32) - TILE_CENTER;
        let dy = (ly as i32) - (TILE_CENTER + 1);
        let r = 6 + pulse;
        let dist_sq = dx * dx + dy * dy;

        // Sparking fuse on top
        if (1..=3).contains(&dx) && (-9..=-6).contains(&dy) {
            return Some(if (self.ticks & 1) == 0 && dx >= 2 && dy <= -7 {
                SPARK_BRIGHT
            } else if dx >= 2 && dy <= -7 {
                SPARK_HOT
            } else {
                FUSE_CORD
            });
        }

        if dist_sq <= r * r {
            if dist_sq >= (r - 1) * (r - 1) {
                return Some(BOMB_OUTLINE);
            }
            if dx <= -2 && dy <= -2 && dist_sq <= (r - 2) * (r - 2) {
                return Some(BOMB_SHINE);
            }
            if self.bomb.fuse_ms() < 600 && (self.ticks & 1) == 0 {
                return Some(FLAME_OUTER);
            }
            return Some(BOMB_BODY);
        }
        None
    }
}

/// Flickering explosion flame segment inside a tile.
#[derive(Clone, Copy)]
pub(crate) struct FlameSprite<'a> {
    flame: &'a Flame,
    ticks: u32,
}

impl<'a> FlameSprite<'a> {
    #[must_use]
    pub(crate) const fn new(flame: &'a Flame, ticks: u32) -> Self {
        Self { flame, ticks }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, lx: u32, ly: u32) -> Option<Color> {
        let cx = (lx as i32) - TILE_CENTER;
        let cy = (ly as i32) - TILE_CENTER;
        let ax = cx.abs();
        let ay = cy.abs();
        let shrink = if self.flame.remaining_ms() < 140 {
            2
        } else {
            0
        };
        let width = (7 - shrink).max(3);
        let flicker = (self.ticks & 1) as i32;

        let (perp, within_tip) = match self.flame.kind() {
            FlameKind::Center => {
                if ax > width && ay > width {
                    return None;
                }
                return Some(if ax <= 3 && ay <= 3 {
                    FLAME_CORE
                } else if ax <= 5 || ay <= 5 {
                    FLAME_MID
                } else {
                    FLAME_OUTER
                });
            }
            FlameKind::Horizontal => (ay, true),
            FlameKind::Vertical => (ax, true),
            FlameKind::TipUp => (ax, cy >= -width),
            FlameKind::TipDown => (ax, cy <= width),
            FlameKind::TipLeft => (ay, cx >= -width),
            FlameKind::TipRight => (ay, cx <= width),
        };
        if perp > width - flicker || !within_tip {
            return None;
        }
        Some(if perp <= 2 {
            FLAME_CORE
        } else if perp <= 4 {
            FLAME_MID
        } else {
            FLAME_OUTER
        })
    }
}

/// Disintegrating brick particle overlay for a destroyed soft block.
#[derive(Clone, Copy)]
pub(crate) struct CrumbleSprite {
    remaining_ms: u16,
}

impl CrumbleSprite {
    #[must_use]
    pub(crate) const fn new(remaining_ms: u16) -> Self {
        Self { remaining_ms }
    }

    #[inline]
    #[must_use]
    pub(crate) const fn color_at(self, lx: u32, ly: u32) -> Option<Color> {
        let phase = (self.remaining_ms / 110) as u32;
        let hash = (lx.wrapping_mul(7) ^ ly.wrapping_mul(13) ^ phase.wrapping_mul(5)) & 7;
        if hash <= phase + 1 {
            Some(if hash & 1 == 0 {
                BRICK_LIGHT
            } else {
                BRICK_DARK
            })
        } else {
            None
        }
    }
}

/// Pulsing SNES floor power-up icon inside a tile.
#[derive(Clone, Copy)]
pub(crate) struct PowerUpSprite {
    kind: PowerUpKind,
    ticks: u32,
}

impl PowerUpSprite {
    #[must_use]
    pub(crate) const fn new(kind: PowerUpKind, ticks: u32) -> Self {
        Self { kind, ticks }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, lx: u32, ly: u32) -> Option<Color> {
        if !(2..TILE_SIZE - 2).contains(&lx) || !(2..TILE_SIZE - 2).contains(&ly) {
            return None;
        }
        // Animated pulsing golden frame
        if lx == 2 || lx == TILE_SIZE - 3 || ly == 2 || ly == TILE_SIZE - 3 {
            return Some(if (self.ticks / 4) & 1 == 0 {
                ITEM_FRAME
            } else {
                ITEM_FRAME_BRIGHT
            });
        }
        let dx = (lx as i32) - TILE_CENTER;
        let dy = (ly as i32) - TILE_CENTER;
        Some(match self.kind {
            PowerUpKind::BombUp => {
                if dx * dx + dy * dy <= 16 {
                    if dx < 0 && dy < 0 {
                        BOMB_SHINE
                    } else {
                        BOMB_BODY
                    }
                } else if dx == 2 && dy == -5 {
                    SPARK_BRIGHT
                } else {
                    ITEM_BG_BOMB
                }
            }
            PowerUpKind::FireUp => {
                if dx.abs() + dy.abs() <= 4 || ((0..=4).contains(&dy) && dx.abs() <= 3) {
                    if dx.abs() <= 1 && (-1..=2).contains(&dy) {
                        FLAME_CORE
                    } else {
                        FLAME_MID
                    }
                } else {
                    ITEM_BG_FIRE
                }
            }
            PowerUpKind::SpeedUp => {
                // Classic lightning bolt / winged boot silhouette
                let bolt = (dy <= 0 && (-1..=2).contains(&dx))
                    || (dy > 0 && dy <= 4 && (-2..=1).contains(&dx))
                    || (dy == 0 && dx.abs() <= 3);
                if bolt {
                    SPARK_BRIGHT
                } else {
                    ITEM_BG_SPEED
                }
            }
        })
    }
}
