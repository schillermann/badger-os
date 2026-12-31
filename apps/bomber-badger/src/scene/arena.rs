//! Main playable arena surface, embedded top-border countdown bar, 12 themed terrain palettes,
//! floor gimmicks (springs, conveyors, tunnels, warp pads, flowers), moving bombs, and Light Zone
//! integer spotlight shading.

use badger_compositor::Color;

use crate::arena::{ArenaDesign, Direction, FloorFeature, GridPos, Tile, TILE_SIZE};
use crate::engine::{BomberBadgerSession, ROUND_DURATION_MS};
use crate::entity::{CellEffect, Spotlight};

use super::palette::{
    dim_half, StagePalette, FLAME_CORE, FLAME_MID, FLAME_OUTER, SPARK_BRIGHT, TIMER_EMPTY,
    TIMER_SAFE,
};
use super::sprites::{
    BombSprite, CrumbleSprite, FlameSprite, LawnmowerSprite, MovingBombSprite, PlayerFigure,
    PowerUpSprite,
};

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
        // Top-border SNES round countdown bar (never darkened by Light Zone).
        if let Some(color) =
            TimerBar::new(self.session.round_ms_left(), self.session.surface_width()).color_at(x, y)
        {
            return color;
        }

        let raw = self.lit_pixel(x, y);

        // Stage 9 (Light Zone): apply zero-heap integer spotlight & flame-glow darkening pass.
        if let Some(spots) = self.session.spotlights() {
            let px = x as i32;
            let py = y as i32;
            return self.apply_light_zone_mask(raw, px, py, spots);
        }
        raw
    }

    fn lit_pixel(self, x: u32, y: u32) -> Color {
        let col = (x / TILE_SIZE) as u8;
        let row = (y / TILE_SIZE) as u8;
        let lx = x % TILE_SIZE;
        let ly = y % TILE_SIZE;
        let tile_pos = GridPos::new(col, row);
        let ticks = self.session.ticks();
        let design = self.session.map().design();
        let palette = StagePalette::for_design(design);
        let px = x as i32;
        let py = y as i32;

        // 0. Overhead Tunnel Arch (Stage 6) — drawn ABOVE players & planted bombs.
        if self.session.map().feature(tile_pos) == FloorFeature::TunnelArch {
            let flame_inside = self.session.flame_at(tile_pos).is_some();
            return TunnelArchTile::new(palette, flame_inside, ticks).pixel(lx, ly);
        }

        if let Some(color) = self.moving_bomb_pixel(px, py, ticks, true) {
            return color;
        }
        if let Some(color) = self.actor_pixel(px, py, ticks) {
            return color;
        }
        if let Some(color) = self.moving_bomb_pixel(px, py, ticks, false) {
            return color;
        }
        if let Some(color) = self.effect_and_item_pixel(tile_pos, lx, ly, ticks) {
            return color;
        }
        self.terrain_pixel(design, palette, tile_pos, lx, ly, ticks)
    }

    fn moving_bomb_pixel(self, px: i32, py: i32, ticks: u32, high_layer: bool) -> Option<Color> {
        for mb in self.session.moving_bombs().iter().flatten() {
            if mb.is_high_layer() == high_layer {
                if let Some(color) = MovingBombSprite::new(mb, ticks).color_at(px, py) {
                    return Some(color);
                }
            }
        }
        None
    }

    fn actor_pixel(self, px: i32, py: i32, ticks: u32) -> Option<Color> {
        for player in self.session.players() {
            if let Some(color) = PlayerFigure::new(player, ticks).color_at(px, py) {
                return Some(color);
            }
        }
        if let Some(mowers) = self.session.lawnmowers() {
            for mower in mowers {
                if let Some(color) = LawnmowerSprite::new(mower, ticks).color_at(px, py) {
                    return Some(color);
                }
            }
        }
        None
    }

    fn effect_and_item_pixel(
        self,
        tile_pos: GridPos,
        lx: u32,
        ly: u32,
        ticks: u32,
    ) -> Option<Color> {
        match self.session.effect_at(tile_pos) {
            CellEffect::Empty => {}
            CellEffect::Flame(flame) => {
                if let Some(color) = FlameSprite::new(&flame, ticks).color_at(lx, ly) {
                    return Some(color);
                }
            }
            CellEffect::Bomb(bomb) => {
                if let Some(color) = BombSprite::new(&bomb, ticks).color_at(lx, ly) {
                    return Some(color);
                }
            }
            CellEffect::Crumble(crumble) => {
                if let Some(color) = CrumbleSprite::new(crumble.remaining_ms()).color_at(lx, ly) {
                    return Some(color);
                }
            }
        }
        if let Some(item) = self.session.map().item(tile_pos) {
            if let Some(color) = PowerUpSprite::new(item, ticks).color_at(lx, ly) {
                return Some(color);
            }
        }
        if self.session.flower_sprout_at(tile_pos) {
            let dx = (lx as i32) - 10;
            let dy = (ly as i32) - 11;
            if dx.abs() <= 2 && (-2..=3).contains(&dy) {
                return Some(Color::rgb(0x78, 0xF0, 0x58));
            }
        }
        None
    }

    fn terrain_pixel(
        self,
        design: ArenaDesign,
        palette: StagePalette,
        tile_pos: GridPos,
        lx: u32,
        ly: u32,
        ticks: u32,
    ) -> Color {
        match self.session.map().tile(tile_pos) {
            Tile::BorderWall => BorderTile(palette).pixel(lx, ly),
            Tile::HardPillar => PillarTile(palette).pixel(lx, ly),
            Tile::SoftBlock => {
                if design == ArenaDesign::FlowerZone {
                    FlowerBlockTile::new(tile_pos.col, tile_pos.row).pixel(lx, ly)
                } else {
                    BrickTile(palette).pixel(lx, ly)
                }
            }
            Tile::Floor => match self.session.map().feature(tile_pos) {
                FloorFeature::SpringPad => SpringPadTile(ticks).pixel(lx, ly),
                FloorFeature::Conveyor(dir) => ConveyorTile::new(dir, ticks).pixel(lx, ly),
                FloorFeature::WarpPad(id) => WarpPadTile::new(id, ticks).pixel(lx, ly),
                FloorFeature::None | FloorFeature::TunnelArch => {
                    let floor = if self.has_wall_above(tile_pos.col, tile_pos.row) {
                        FloorTile::shaded(palette, tile_pos.col, tile_pos.row)
                    } else {
                        FloorTile::sunlit(palette, tile_pos.col, tile_pos.row)
                    };
                    floor.pixel(lx, ly)
                }
            },
        }
    }

    fn apply_light_zone_mask(self, raw: Color, px: i32, py: i32, spots: &[Spotlight; 3]) -> Color {
        let mut in_penumbra = false;
        for spot in spots {
            match spot.illumination_at(px, py) {
                2 => return raw,
                1 => in_penumbra = true,
                _ => {}
            }
        }

        // Local tile glow: active flames & ticking bombs illuminate their neighborhood.
        let col = (px / (TILE_SIZE as i32)) as u8;
        let row = (py / (TILE_SIZE as i32)) as u8;
        let min_c = col.saturating_sub(2);
        let max_c = (col + 2).min(self.session.map().cols() - 1);
        let min_r = row.saturating_sub(2);
        let max_r = (row + 2).min(self.session.map().rows() - 1);
        for r in min_r..=max_r {
            for c in min_c..=max_c {
                match self.session.effect_at(GridPos::new(c, r)) {
                    CellEffect::Flame(_) => {
                        let fx = i32::from(c) * (TILE_SIZE as i32) + 10;
                        let fy = i32::from(r) * (TILE_SIZE as i32) + 10;
                        let d2 = (px - fx) * (px - fx) + (py - fy) * (py - fy);
                        if d2 <= 2200 {
                            return raw;
                        }
                        if d2 <= 3200 {
                            in_penumbra = true;
                        }
                    }
                    CellEffect::Bomb(_) => {
                        let bx = i32::from(c) * (TILE_SIZE as i32) + 10;
                        let by = i32::from(r) * (TILE_SIZE as i32) + 10;
                        let d2 = (px - bx) * (px - bx) + (py - by) * (py - by);
                        if d2 <= 260 {
                            in_penumbra = true;
                        }
                    }
                    _ => {}
                }
            }
        }

        if in_penumbra {
            dim_half(raw)
        } else {
            Color::rgb(raw.red() >> 4, raw.green() >> 4, (raw.blue() >> 4).max(8))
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
    surface_width: u32,
}

impl TimerBar {
    const TOP: u32 = 6;
    const BOTTOM: u32 = 12;
    const LEFT: u32 = 22;

    #[must_use]
    const fn new(round_ms_left: u32, surface_width: u32) -> Self {
        Self {
            round_ms_left,
            surface_width,
        }
    }

    #[must_use]
    const fn color_at(self, x: u32, y: u32) -> Option<Color> {
        let right = self.surface_width - 23;
        if y < Self::TOP || y > Self::BOTTOM || x < Self::LEFT || x > right {
            return None;
        }
        if y == Self::TOP || y == Self::BOTTOM || x == Self::LEFT || x == right {
            return Some(Color::rgb(0x16, 0x1E, 0x28));
        }
        let inner_w = right - Self::LEFT - 1;
        let fill_w =
            (((self.round_ms_left as u64) * (inner_w as u64)) / (ROUND_DURATION_MS as u64)) as u32;
        let fill_color = if self.round_ms_left <= 20_000 {
            FLAME_OUTER
        } else if self.round_ms_left <= 45_000 {
            FLAME_MID
        } else {
            TIMER_SAFE
        };
        if (x - Self::LEFT - 1) < fill_w {
            Some(fill_color)
        } else {
            Some(TIMER_EMPTY)
        }
    }
}

#[derive(Clone, Copy)]
struct BorderTile(StagePalette);

impl BorderTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if ly <= 1 || lx <= 1 {
            self.0.border.light
        } else if ly >= TILE_SIZE - 2 || lx >= TILE_SIZE - 2 {
            self.0.border.dark
        } else {
            self.0.border.base
        }
    }
}

#[derive(Clone, Copy)]
struct PillarTile(StagePalette);

impl PillarTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if ly < 3 || lx < 2 {
            self.0.pillar.top
        } else if ly >= TILE_SIZE - 3 || lx >= TILE_SIZE - 2 {
            self.0.pillar.shadow
        } else if (lx == 4 || lx == TILE_SIZE - 5) && (ly == 4 || ly == TILE_SIZE - 5) {
            self.0.pillar.rivet
        } else {
            self.0.pillar.face
        }
    }
}

#[derive(Clone, Copy)]
struct BrickTile(StagePalette);

impl BrickTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        let mortar_h = ly == 0 || ly == 6 || ly == 13 || ly == TILE_SIZE - 1;
        let row_band = ly / 7;
        let mortar_v = if row_band & 1 == 0 {
            lx == 0 || lx == 10 || lx == TILE_SIZE - 1
        } else {
            lx == 5 || lx == 15
        };
        if mortar_h || mortar_v {
            self.0.brick.mortar
        } else if ly == 1 || ly == 7 || ly == 14 {
            self.0.brick.light
        } else if ly == 5 || ly == 12 || ly == TILE_SIZE - 2 {
            self.0.brick.dark
        } else {
            self.0.brick.face
        }
    }
}

/// Blooming flower bush soft block for [`ArenaDesign::FlowerZone`].
#[derive(Clone, Copy)]
struct FlowerBlockTile {
    col: u8,
    row: u8,
}

impl FlowerBlockTile {
    const fn new(col: u8, row: u8) -> Self {
        Self { col, row }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        let dx = (lx as i32) - 10;
        let dy = (ly as i32) - 10;
        let r2 = dx * dx + dy * dy;
        let petal_color = match (self.col.wrapping_add(self.row)) % 3 {
            0 => Color::rgb(0xFF, 0x64, 0x9C), // pink blossom
            1 => Color::rgb(0xFF, 0xD8, 0x3C), // sunflower
            _ => Color::rgb(0x64, 0xC8, 0xFF), // sky bluebell
        };
        if r2 <= 6 {
            FLAME_MID
        } else if ((dx - 4) * (dx - 4) + dy * dy <= 10)
            || ((dx + 4) * (dx + 4) + dy * dy <= 10)
            || (dx * dx + (dy - 4) * (dy - 4) <= 10)
            || (dx * dx + (dy + 4) * (dy + 4) <= 10)
        {
            petal_color
        } else if lx == 0 || ly == 0 || lx == TILE_SIZE - 1 || ly == TILE_SIZE - 1 {
            Color::rgb(0x1E, 0x52, 0x20)
        } else if ((lx + ly) & 3) == 0 {
            Color::rgb(0x4E, 0xAE, 0x46)
        } else {
            Color::rgb(0x30, 0x80, 0x32)
        }
    }
}

/// Coiled spring pad tile for [`ArenaDesign::JumpZone`].
#[derive(Clone, Copy)]
struct SpringPadTile(u32);

impl SpringPadTile {
    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        let dx = (lx as i32) - 10;
        let dy = (ly as i32) - 10;
        let r2 = dx * dx + dy * dy;
        if r2 <= 16 {
            if (self.0 / 5) & 1 == 0 {
                SPARK_BRIGHT
            } else {
                FLAME_MID
            }
        } else if r2 <= 42 {
            Color::rgb(0xD8, 0x86, 0x24)
        } else if r2 <= 64 {
            Color::rgb(0x2A, 0x32, 0x3C)
        } else {
            Color::rgb(0x36, 0x88, 0x68)
        }
    }
}

/// Animated scrolling conveyor belt tile for [`ArenaDesign::BeltZone`].
#[derive(Clone, Copy)]
struct ConveyorTile {
    dir: Direction,
    ticks: u32,
}

impl ConveyorTile {
    const fn new(dir: Direction, ticks: u32) -> Self {
        Self { dir, ticks }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        if lx == 0 || lx == TILE_SIZE - 1 || ly == 0 || ly == TILE_SIZE - 1 {
            return Color::rgb(0x28, 0x30, 0x3A);
        }
        let phase = (self.ticks / 2) % 8;
        let (along, across) = match self.dir {
            Direction::Right => (lx.wrapping_sub(phase), ly),
            Direction::Left => (lx.wrapping_add(phase), ly),
            Direction::Down => (ly.wrapping_sub(phase), lx),
            Direction::Up => (ly.wrapping_add(phase), lx),
        };
        let dist_mid = across.abs_diff(10);
        if (along.wrapping_add(dist_mid / 2)) % 8 < 2 {
            Color::rgb(0xF0, 0xC8, 0x38)
        } else {
            Color::rgb(0x38, 0x40, 0x4C)
        }
    }
}

/// Overhead tunnel roof tile for [`ArenaDesign::TunnelZone`] (hides players & bombs below).
#[derive(Clone, Copy)]
struct TunnelArchTile {
    palette: StagePalette,
    flame_inside: bool,
    ticks: u32,
}

impl TunnelArchTile {
    const fn new(palette: StagePalette, flame_inside: bool, ticks: u32) -> Self {
        Self {
            palette,
            flame_inside,
            ticks,
        }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        // Small center vent glows fiery orange when an explosion detonates inside the tunnel!
        if self.flame_inside && lx >= 7 && lx <= 12 && ly >= 7 && ly <= 12 {
            return if (self.ticks & 1) == 0 {
                FLAME_CORE
            } else {
                FLAME_OUTER
            };
        }
        if lx <= 1 || ly <= 1 {
            self.palette.border.light
        } else if lx >= TILE_SIZE - 2
            || ly >= TILE_SIZE - 2
            || ((lx == 5 || lx == 14) && ly >= 3 && ly <= 16)
        {
            self.palette.border.dark
        } else {
            self.palette.border.base
        }
    }
}

/// Swirling sci-fi teleporter pad for [`ArenaDesign::WarpZone`].
#[derive(Clone, Copy)]
struct WarpPadTile {
    id: u8,
    ticks: u32,
}

impl WarpPadTile {
    const fn new(id: u8, ticks: u32) -> Self {
        Self { id, ticks }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, lx: u32, ly: u32) -> Color {
        let dx = (lx as i32) - 10;
        let dy = (ly as i32) - 10;
        let r2 = dx * dx + dy * dy;
        let pulse = ((self.ticks / 4 + (self.id as u32)) & 1) == 0;
        if r2 <= 12 {
            if pulse {
                Color::rgb(0xFF, 0xFF, 0xFF)
            } else {
                Color::rgb(0x60, 0xF4, 0xFF)
            }
        } else if r2 <= 36 {
            Color::rgb(0x28, 0xC8, 0xF0)
        } else if r2 <= 64 {
            Color::rgb(0x64, 0x38, 0xC8)
        } else {
            Color::rgb(0x24, 0x4C, 0x6A)
        }
    }
}

#[derive(Clone, Copy)]
struct FloorTile {
    palette: StagePalette,
    col: u8,
    row: u8,
    shaded: bool,
}

impl FloorTile {
    #[must_use]
    const fn sunlit(palette: StagePalette, col: u8, row: u8) -> Self {
        Self {
            palette,
            col,
            row,
            shaded: false,
        }
    }

    #[must_use]
    const fn shaded(palette: StagePalette, col: u8, row: u8) -> Self {
        Self {
            palette,
            col,
            row,
            shaded: true,
        }
    }

    #[inline]
    #[must_use]
    const fn pixel(self, _lx: u32, ly: u32) -> Color {
        if self.shaded && ly < 4 {
            self.palette.floor.shadow
        } else if (self.col.wrapping_add(self.row)) & 1 == 0 {
            self.palette.floor.light
        } else {
            self.palette.floor.dark
        }
    }
}
