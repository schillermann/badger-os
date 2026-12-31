//! Procedural SNES-style sprites for players, stationary & moving bombs, lawnmowers, flames,
//! all 7 Battle Mode power-ups, and crumbling bricks.

use badger_compositor::{Color, HudFigureColors};

use crate::arena::{Direction, PowerUpKind, SUB_SCALE, TILE_SIZE};
use crate::entity::{
    Bomb, Flame, FlameKind, Lawnmower, MovingBomb, MovingBombKind, Player, PlayerLife, SkullAilment,
};

use super::palette::{
    player_outfit, BOMB_BODY, BOMB_OUTLINE, BOMB_SHINE, BRICK_DARK, BRICK_LIGHT, CURSE_AURA,
    FLAME_CORE, FLAME_MID, FLAME_OUTER, FUSE_CORD, ITEM_BG_BOMB, ITEM_BG_FIRE, ITEM_BG_FULL_FIRE,
    ITEM_BG_GLOVE, ITEM_BG_KICK, ITEM_BG_SKULL, ITEM_BG_SPEED, ITEM_FRAME, ITEM_FRAME_BRIGHT,
    SHADOW_DARK, SKULL_BONE, SPARK_BRIGHT, SPARK_HOT, SPRITE_OUTLINE,
};

const TILE_CENTER: i32 = (TILE_SIZE / 2) as i32;

/// Narrow 2-method contract for arena-space sprites supporting fast scanline overlay clipping.
pub(crate) trait RowSprite: Copy {
    /// Inclusive horizontal pixel span `[min_x, max_x]` if this sprite intersects scanline `py`.
    fn bounds_x_for_row(self, py: i32) -> Option<(i32, i32)>;
    /// Color at arena pixel `(px, py)`, or `None` when transparent.
    fn color_at(self, px: i32, py: i32) -> Option<Color>;
}

/// Walk-cycle foot lift state for [`BomberSprite`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stride {
    Idle,
    Left,
    Right,
}

/// SNES 16-bit Pixel Badger figure sprite centered at `(0, 0)`.
#[derive(Clone, Copy)]
pub(crate) struct BomberSprite {
    outfit: HudFigureColors,
    stride: Stride,
}

impl BomberSprite {
    #[must_use]
    pub(crate) const fn new(outfit: HudFigureColors, stride: Stride) -> Self {
        Self { outfit, stride }
    }

    #[inline]
    #[must_use]
    pub(crate) const fn color_at(self, dx: i32, dy: i32) -> Option<Color> {
        let lifted = dy >= 6
            && ((dx < 0 && matches!(self.stride, Stride::Left))
                || (dx > 0 && matches!(self.stride, Stride::Right)));
        self.outfit.pixel_at(dx, if lifted { dy + 1 } else { dy })
    }
}

/// Arena-space player figure positioned at the player's sub-tile center (supporting Jump Zone
/// parabolic arcs, Skull invisibility, and curse aura flicker).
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
    fn is_visible(self) -> bool {
        !matches!(self.player.life(), PlayerLife::Dead)
            && !(matches!(self.player.life(), PlayerLife::Dying { .. }) && (self.ticks & 1) == 0)
    }

    #[inline]
    fn center(self) -> (i32, i32) {
        (
            (self.player.pos().x * (TILE_SIZE as i32)) / SUB_SCALE,
            (self.player.pos().y * (TILE_SIZE as i32)) / SUB_SCALE,
        )
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, px: i32, py: i32) -> Option<Color> {
        if !self.is_visible() {
            return None;
        }
        let (center_x, center_y) = self.center();
        let lift = self.player.jump_lift_px();

        // Skull Invisible ailment: hide figure except a subtle ground shadow pulse every 16 ticks.
        if self.player.stats().ailment_kind() == Some(SkullAilment::Invisible) {
            let dx = px - center_x;
            let dy = py - (center_y + 7);
            if (self.ticks % 16) < 3 && dx * dx + dy * dy * 4 <= 20 {
                return Some(SHADOW_DARK);
            }
            return None;
        }

        let stride = if self.player.is_moving() {
            if (self.player.walk_phase() / 3) & 1 == 0 {
                Stride::Right
            } else {
                Stride::Left
            }
        } else {
            Stride::Idle
        };
        let base_outfit = player_outfit(usize::from(self.player.id()));
        let outfit = if self.player.stats().ailment().is_some() && (self.ticks / 3) & 1 == 0 {
            base_outfit.with_accent(CURSE_AURA)
        } else {
            base_outfit
        };

        if let Some(color) =
            BomberSprite::new(outfit, stride).color_at(px - center_x, py - (center_y - lift))
        {
            return Some(color);
        }

        // Ground shadow ellipse beneath airborne jumping players.
        if lift > 0 {
            let sdx = px - center_x;
            let sdy = py - (center_y + 7);
            if sdx * sdx + sdy * sdy * 4 <= 25 {
                return Some(SHADOW_DARK);
            }
        }
        None
    }
}

impl RowSprite for PlayerFigure<'_> {
    #[inline]
    fn bounds_x_for_row(self, py: i32) -> Option<(i32, i32)> {
        if !self.is_visible() {
            return None;
        }
        let (center_x, center_y) = self.center();
        let lift = self.player.jump_lift_px();
        if py < center_y - lift - 9 || py > center_y + 9 {
            return None;
        }
        Some((center_x - 7, center_x + 7))
    }

    #[inline]
    fn color_at(self, px: i32, py: i32) -> Option<Color> {
        Self::color_at(self, px, py)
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
        bomb_disc_color(
            (lx as i32) - TILE_CENTER,
            (ly as i32) - (TILE_CENTER + 1),
            self.bomb.fuse_ms(),
            self.ticks,
        )
    }
}

#[inline]
fn bomb_disc_color(dx: i32, dy: i32, fuse_ms: u16, ticks: u32) -> Option<Color> {
    let pulse_period = if fuse_ms < 700 { 2 } else { 5 };
    let pulse = ((ticks / pulse_period) & 1) as i32;
    let r = 6 + pulse;
    let dist_sq = dx * dx + dy * dy;

    // Sparking fuse on top
    if (1..=3).contains(&dx) && (-9..=-6).contains(&dy) {
        return Some(if (ticks & 1) == 0 && dx >= 2 && dy <= -7 {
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
        if fuse_ms < 600 && (ticks & 1) == 0 {
            return Some(FLAME_OUTER);
        }
        return Some(BOMB_BODY);
    }
    None
}

/// Arena-space sprite for a sliding, airborne (Power Glove), or sky-dropping (Bomb Zone) bomb.
#[derive(Clone, Copy)]
pub(crate) struct MovingBombSprite<'a> {
    bomb: &'a MovingBomb,
    ticks: u32,
}

impl<'a> MovingBombSprite<'a> {
    #[must_use]
    pub(crate) const fn new(bomb: &'a MovingBomb, ticks: u32) -> Self {
        Self { bomb, ticks }
    }

    #[inline]
    fn center(self) -> (i32, i32) {
        (
            (self.bomb.pos().x * (TILE_SIZE as i32)) / SUB_SCALE,
            (self.bomb.pos().y * (TILE_SIZE as i32)) / SUB_SCALE,
        )
    }

    #[inline]
    const fn drop_lift(remaining_ms: u16) -> i32 {
        let lift = remaining_ms as i32 / 18;
        if lift > 48 {
            48
        } else {
            lift
        }
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, px: i32, py: i32) -> Option<Color> {
        let (cx, cy) = self.center();

        match self.bomb.kind() {
            MovingBombKind::Sliding { .. } => {
                bomb_disc_color(px - cx, py - (cy + 1), self.bomb.fuse_ms(), self.ticks)
            }
            MovingBombKind::Airborne { .. } => {
                let lift = 10;
                if let Some(c) = bomb_disc_color(
                    px - cx,
                    py - (cy - lift + 1),
                    self.bomb.fuse_ms(),
                    self.ticks,
                ) {
                    return Some(c);
                }
                let sdx = px - cx;
                let sdy = py - (cy + 6);
                if sdx * sdx + sdy * sdy * 3 <= 24 {
                    return Some(SHADOW_DARK);
                }
                None
            }
            MovingBombKind::SkyDrop { remaining_ms, .. } => {
                // Falling bomb descending from above + pulsing warning target reticle on the floor.
                let drop_lift = Self::drop_lift(remaining_ms);
                if let Some(c) = bomb_disc_color(
                    px - cx,
                    py - (cy - drop_lift),
                    self.bomb.fuse_ms(),
                    self.ticks,
                ) {
                    return Some(c);
                }
                let dx = px - cx;
                let dy = py - cy;
                let r2 = dx * dx + dy * dy;
                if (30..=49).contains(&r2) && (self.ticks / 2) & 1 == 0 {
                    return Some(FLAME_OUTER);
                }
                if r2 <= 20 {
                    return Some(SHADOW_DARK);
                }
                None
            }
        }
    }
}

impl RowSprite for MovingBombSprite<'_> {
    #[inline]
    fn bounds_x_for_row(self, py: i32) -> Option<(i32, i32)> {
        let (cx, cy) = self.center();
        let (min_y, max_y) = match self.bomb.kind() {
            MovingBombKind::Sliding { .. } => (cy - 8, cy + 8),
            MovingBombKind::Airborne { .. } => (cy - 18, cy + 8),
            MovingBombKind::SkyDrop { remaining_ms, .. } => {
                (cy - Self::drop_lift(remaining_ms) - 9, cy + 7)
            }
        };
        if py < min_y || py > max_y {
            return None;
        }
        Some((cx - 7, cx + 7))
    }

    #[inline]
    fn color_at(self, px: i32, py: i32) -> Option<Color> {
        Self::color_at(self, px, py)
    }
}

/// Patrolling red/silver mini-lawnmower sprite for [`crate::ArenaDesign::FlowerZone`].
#[derive(Clone, Copy)]
pub(crate) struct LawnmowerSprite<'a> {
    mower: &'a Lawnmower,
    ticks: u32,
}

impl<'a> LawnmowerSprite<'a> {
    const HALF_W: i32 = 8;
    const HALF_H: i32 = 7;

    #[must_use]
    pub(crate) const fn new(mower: &'a Lawnmower, ticks: u32) -> Self {
        Self { mower, ticks }
    }

    #[inline]
    fn center(self) -> (i32, i32) {
        (
            (self.mower.pos().x * (TILE_SIZE as i32)) / SUB_SCALE,
            (self.mower.pos().y * (TILE_SIZE as i32)) / SUB_SCALE,
        )
    }

    #[inline]
    #[must_use]
    pub(crate) fn color_at(self, px: i32, py: i32) -> Option<Color> {
        let (cx, cy) = self.center();
        let dx = px - cx;
        let dy = py - cy;
        if dx.abs() > Self::HALF_W || dy.abs() > Self::HALF_H {
            return None;
        }
        let front_sign = if self.mower.dir() == Direction::Right {
            1
        } else {
            -1
        };
        // Spinning front silver mower blade
        if dx == front_sign * 7 && dy.abs() <= 4 && ((self.ticks as i32 + dy) & 1 == 0) {
            return Some(Color::rgb(0xE2, 0xEC, 0xF4));
        }
        // Four dark wheels at top/bottom corners
        if (dy.abs() == 5 || dy.abs() == 6) && (dx.abs() >= 3 && dx.abs() <= 6) {
            return Some(SPRITE_OUTLINE);
        }
        // Red chassis body
        if dx.abs() <= 6 && dy.abs() <= 4 {
            if dx.abs() == 6 || dy.abs() == 4 {
                return Some(SPRITE_OUTLINE);
            }
            if dx.abs() <= 2 && dy.abs() <= 2 {
                return Some(Color::rgb(0x36, 0x3C, 0x48)); // engine block
            }
            return Some(Color::rgb(0xDC, 0x2C, 0x2C));
        }
        None
    }
}

impl RowSprite for LawnmowerSprite<'_> {
    #[inline]
    fn bounds_x_for_row(self, py: i32) -> Option<(i32, i32)> {
        let (cx, cy) = self.center();
        if (py - cy).abs() > Self::HALF_H {
            return None;
        }
        Some((cx - Self::HALF_W, cx + Self::HALF_W))
    }

    #[inline]
    fn color_at(self, px: i32, py: i32) -> Option<Color> {
        Self::color_at(self, px, py)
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

/// Pulsing SNES floor power-up icon inside a tile (supports all 7 Battle Mode items).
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
        // Animated pulsing frame (purple warning border for Skull, golden for beneficial items)
        if lx == 2 || lx == TILE_SIZE - 3 || ly == 2 || ly == TILE_SIZE - 3 {
            return Some(if self.kind == PowerUpKind::Skull {
                if (self.ticks / 4) & 1 == 0 {
                    CURSE_AURA
                } else {
                    SKULL_BONE
                }
            } else if (self.ticks / 4) & 1 == 0 {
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
            PowerUpKind::FullFire => {
                // Radiant golden-red starburst flame
                if dx.abs() + dy.abs() <= 5
                    || (dx.abs() <= 4 && dy.abs() <= 4 && (dx == 0 || dy == 0))
                {
                    if dx.abs() <= 2 && dy.abs() <= 2 {
                        FLAME_CORE
                    } else {
                        SPARK_BRIGHT
                    }
                } else {
                    ITEM_BG_FULL_FIRE
                }
            }
            PowerUpKind::SpeedUp => {
                // Classic lightning bolt / winged skate silhouette
                let bolt = (dy <= 0 && (-1..=2).contains(&dx))
                    || (dy > 0 && dy <= 4 && (-2..=1).contains(&dx))
                    || (dy == 0 && dx.abs() <= 3);
                if bolt {
                    SPARK_BRIGHT
                } else {
                    ITEM_BG_SPEED
                }
            }
            PowerUpKind::BombKick => {
                // Boot silhouette kicking right
                let boot = ((-4..=0).contains(&dx) && (-4..=3).contains(&dy))
                    || ((0..=4).contains(&dx) && (1..=4).contains(&dy));
                if boot {
                    FLAME_MID
                } else {
                    ITEM_BG_KICK
                }
            }
            PowerUpKind::PowerGlove => {
                // Boxing glove silhouette
                let glove =
                    (dx * dx + dy * dy <= 16) || ((-3..=2).contains(&dx) && (3..=5).contains(&dy));
                if glove {
                    if dx <= -1 && dy <= -1 {
                        SPARK_BRIGHT
                    } else {
                        FLAME_OUTER
                    }
                } else {
                    ITEM_BG_GLOVE
                }
            }
            PowerUpKind::Skull => {
                // Cranium + hollow dark eyes + jaw teeth
                let cranium = dx * dx + (dy + 1) * (dy + 1) <= 18;
                let jaw = (-2..=2).contains(&dx) && (3..=5).contains(&dy);
                if (dx == -2 || dx == 2) && (-1..=0).contains(&dy) {
                    SPRITE_OUTLINE
                } else if cranium || jaw {
                    SKULL_BONE
                } else {
                    ITEM_BG_SKULL
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::palette::ACCENT_GOLD;

    #[test]
    fn pixel_badger_sprite_renders_ears_stripes_face_tunic_and_boots() {
        for slot in 0..4 {
            let outfit = player_outfit(slot);
            let sprite = BomberSprite::new(outfit, Stride::Idle);

            // Ears, center blaze, stripes, eyes, nose, tunic, buckle, boots
            assert_eq!(sprite.color_at(-5, -8), outfit.pixel_at(0, -6));
            assert_eq!(sprite.color_at(5, -8), outfit.pixel_at(0, -6));
            assert_eq!(sprite.color_at(0, -9), None);
            assert_ne!(sprite.color_at(0, -6), sprite.color_at(-3, -6));
            assert_eq!(sprite.color_at(-2, -4), Some(SPRITE_OUTLINE));
            assert_eq!(sprite.color_at(2, -4), Some(SPRITE_OUTLINE));
            assert_eq!(sprite.color_at(0, -2), Some(SPRITE_OUTLINE));
            assert_eq!(sprite.color_at(0, 4), Some(ACCENT_GOLD));
            assert_eq!(sprite.color_at(-3, 6), Some(outfit.accent()));
            assert_eq!(sprite.color_at(3, 6), Some(outfit.accent()));

            // Strict sprite bounding box
            assert_eq!(sprite.color_at(-8, 0), None);
            assert_eq!(sprite.color_at(8, 0), None);
            assert_eq!(sprite.color_at(0, -10), None);
            assert_eq!(sprite.color_at(0, 9), None);
        }
    }

    #[test]
    fn pixel_badger_walk_stride_lifts_alternating_boots() {
        let outfit = player_outfit(0);
        let idle = BomberSprite::new(outfit, Stride::Idle);
        let left_lifted = BomberSprite::new(outfit, Stride::Left);
        let right_lifted = BomberSprite::new(outfit, Stride::Right);

        assert_eq!(idle.color_at(-3, 8), Some(SPRITE_OUTLINE));
        assert_eq!(idle.color_at(3, 8), Some(SPRITE_OUTLINE));

        assert_eq!(left_lifted.color_at(-3, 8), None);
        assert_eq!(left_lifted.color_at(3, 8), Some(SPRITE_OUTLINE));

        assert_eq!(right_lifted.color_at(-3, 8), Some(SPRITE_OUTLINE));
        assert_eq!(right_lifted.color_at(3, 8), None);
    }
}
