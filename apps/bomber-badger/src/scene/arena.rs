//! Main playable arena surface, embedded top-border countdown bar, and SNES terrain tiles.

use badger_compositor::Color;

use crate::arena::{GridPos, Tile, SURFACE_WIDTH, TILE_SIZE};
use crate::engine::{BomberBadgerSession, ROUND_DURATION_MS};
use crate::entity::CellEffect;

use super::palette::{
    BORDER_BASE, BORDER_DARK, BORDER_LIGHT, BRICK_DARK, BRICK_FACE, BRICK_LIGHT, BRICK_MORTAR,
    FLAME_MID, FLAME_OUTER, GRASS_DARK, GRASS_LIGHT, GRASS_SHADOW, PILLAR_FACE, PILLAR_RIVET,
    PILLAR_SHADOW, PILLAR_TOP, TIMER_EMPTY, TIMER_SAFE,
};
use super::sprites::{BombSprite, CrumbleSprite, FlameSprite, PlayerFigure, PowerUpSprite};

/// Playable SNES arena surface for [`BomberBadgerSession`].
#[derive(Clone, Copy)]
pub(crate) struct ArenaScene<'a> {
    session: &'a BomberBadgerSession,
}

impl<'a> ArenaScene<'a> {
    #[must_use]
    pub(crate) const fn new(session: &'a BomberBadgerSession) -> Self {
        Self { session }
    }

    #[must_use]
    pub(crate) fn pixel(self, x: u32, y: u32) -> Color {
        // Top-border SNES round countdown bar (embedded in top border wall so timer updates
        // smoothly via `TickEffect::MediaOnly` with zero 1-Hz full-viewport HiDPI repaints).
        if let Some(color) = TimerBar::new(self.session.round_ms_left()).color_at(x, y) {
            return color;
        }

        let col = (x / TILE_SIZE) as u8;
        let row = (y / TILE_SIZE) as u8;
        let lx = x % TILE_SIZE;
        let ly = y % TILE_SIZE;
        let tile_pos = GridPos::new(col, row);
        let ticks = self.session.ticks();

        // 1. Active players (front-most layer, checked by pixel proximity to each player's sub-tile center).
        let px = x as i32;
        let py = y as i32;
        for player in self.session.players() {
            if let Some(color) = PlayerFigure::new(player, ticks).color_at(px, py) {
                return color;
            }
        }

        // 2. O(1) dynamic per-tile overlay (flame, bomb, or crumbling soft block).
        match self.session.effect_at(tile_pos) {
            CellEffect::Empty => {}
            CellEffect::Flame(flame) => {
                if let Some(color) = FlameSprite::new(&flame, ticks).color_at(lx, ly) {
                    return color;
                }
            }
            CellEffect::Bomb(bomb) => {
                if let Some(color) = BombSprite::new(&bomb, ticks).color_at(lx, ly) {
                    return color;
                }
            }
            CellEffect::Crumble(crumble) => {
                if let Some(color) = CrumbleSprite::new(crumble.remaining_ms()).color_at(lx, ly) {
                    return color;
                }
            }
        }

        // 3. Revealed power-up item on floor.
        if let Some(item) = self.session.map().item(tile_pos) {
            if let Some(color) = PowerUpSprite::new(item, ticks).color_at(lx, ly) {
                return color;
            }
        }

        // 4. Base terrain tile (border, hard pillar, soft brick, or emerald grass with cast shadow).
        match self.session.map().tile(tile_pos) {
            Tile::BorderWall => BorderTile.pixel(lx, ly),
            Tile::HardPillar => PillarTile.pixel(lx, ly),
            Tile::SoftBlock => BrickTile.pixel(lx, ly),
            Tile::Floor => {
                let grass = if self.has_wall_above(col, row) {
                    GrassTile::shaded(col, row)
                } else {
                    GrassTile::sunlit(col, row)
                };
                grass.pixel(lx, ly)
            }
        }
    }

    fn has_wall_above(self, col: u8, row: u8) -> bool {
        row > 0
            && matches!(
                self.session.map().tile(GridPos::new(col, row - 1)),
                Tile::BorderWall | Tile::HardPillar | Tile::SoftBlock
            )
    }
}

#[derive(Clone, Copy)]
struct TimerBar {
    round_ms_left: u32,
}

impl TimerBar {
    const TOP: u32 = 6;
    const BOTTOM: u32 = 12;
    const LEFT: u32 = 22;
    const RIGHT: u32 = SURFACE_WIDTH - 23;

    #[must_use]
    const fn new(round_ms_left: u32) -> Self {
        Self { round_ms_left }
    }

    #[must_use]
    const fn color_at(self, x: u32, y: u32) -> Option<Color> {
        if y < Self::TOP || y > Self::BOTTOM || x < Self::LEFT || x > Self::RIGHT {
            return None;
        }
        if y == Self::TOP || y == Self::BOTTOM || x == Self::LEFT || x == Self::RIGHT {
            return Some(BORDER_DARK);
        }
        let inner_w = Self::RIGHT - Self::LEFT - 1;
        let filled =
            ((self.round_ms_left as u64 * inner_w as u64) / ROUND_DURATION_MS as u64) as u32;
        let rel_x = x - Self::LEFT - 1;
        Some(if rel_x < filled {
            if self.round_ms_left > 45_000 {
                TIMER_SAFE
            } else if self.round_ms_left > 20_000 {
                FLAME_MID
            } else {
                FLAME_OUTER
            }
        } else {
            TIMER_EMPTY
        })
    }
}

#[derive(Clone, Copy)]
struct GrassTile {
    col: u8,
    row: u8,
    shadow_rows: u32,
}

impl GrassTile {
    #[must_use]
    const fn sunlit(col: u8, row: u8) -> Self {
        Self {
            col,
            row,
            shadow_rows: 0,
        }
    }

    #[must_use]
    const fn shaded(col: u8, row: u8) -> Self {
        Self {
            col,
            row,
            shadow_rows: 3,
        }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if ly < self.shadow_rows {
            return GRASS_SHADOW;
        }
        let checker = (self.col ^ self.row) & 1 == 0;
        // Subtle SNES turf speckle
        if (lx == 4 && ly == 6) || (lx == 14 && ly == 13) {
            return if checker { GRASS_DARK } else { GRASS_LIGHT };
        }
        if checker {
            GRASS_LIGHT
        } else {
            GRASS_DARK
        }
    }
}

#[derive(Clone, Copy)]
struct BorderTile;

impl BorderTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if lx < 2 || ly < 2 {
            BORDER_LIGHT
        } else if lx >= TILE_SIZE - 2
            || ly >= TILE_SIZE - 2
            || ((lx == 5 || lx == 14) && (ly == 5 || ly == 14))
        {
            BORDER_DARK
        } else {
            BORDER_BASE
        }
    }
}

#[derive(Clone, Copy)]
struct PillarTile;

impl PillarTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if lx == 0 || ly == 0 || lx == TILE_SIZE - 1 || ly == TILE_SIZE - 1 {
            return PILLAR_RIVET;
        }
        if lx <= 2 || ly <= 2 {
            return PILLAR_TOP;
        }
        if lx >= TILE_SIZE - 3 || ly >= TILE_SIZE - 3 {
            return PILLAR_SHADOW;
        }
        if (lx == 5 || lx == 14) && (ly == 5 || ly == 14) {
            return PILLAR_RIVET;
        }
        PILLAR_FACE
    }
}

#[derive(Clone, Copy)]
struct BrickTile;

impl BrickTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        // Classic 3-course staggered terracotta brick wall
        let mortar_h = ly == 0 || ly == 6 || ly == 13 || ly == 19;
        let course = if ly < 6 {
            0
        } else if ly < 13 {
            1
        } else {
            2
        };
        let mortar_v = if course == 1 {
            lx == 0 || lx == 10 || lx == 19
        } else {
            lx == 5 || lx == 15
        };
        if mortar_h || mortar_v {
            return BRICK_MORTAR;
        }
        if ly == 1 || ly == 7 || ly == 14 {
            return BRICK_LIGHT;
        }
        if ly == 5 || ly == 12 || ly == 18 {
            return BRICK_DARK;
        }
        BRICK_FACE
    }
}
