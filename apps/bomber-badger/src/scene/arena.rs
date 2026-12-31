//! Main playable arena surface, embedded top-border countdown clock, `Hurry Up` sudden-death
//! banner, 12 themed terrain palettes, floor gimmicks (springs, conveyors, tunnels, warp pads,
//! flowers), moving bombs, and Light Zone integer spotlight shading.

use badger_compositor::Color;

use crate::arena::{ArenaDesign, Direction, FloorFeature, GridPos, PowerUpKind, Tile, TILE_SIZE};
use crate::engine::{BomberBadgerSession, HURRY_UP_TRIGGER_MS};
use crate::entity::{CellEffect, Spotlight};

use super::palette::{
    dim_half, StagePalette, ACCENT_GOLD, CLOCK_BG, CLOCK_BORDER, CLOCK_TEXT, FLAME_CORE, FLAME_MID,
    FLAME_OUTER, HURRY_BANNER_BG, SHADOW_DARK, SPARK_BRIGHT,
};
use super::sprites::{
    BombSprite, CrumbleSprite, FlameSprite, LawnmowerSprite, MovingBombSprite, PlayerFigure,
    PowerUpSprite, RowSprite,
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
        // Top-border centered MM:SS round countdown clock (never darkened by Light Zone).
        if let Some(color) = CountdownClock::new(
            self.session.round_ms_left(),
            self.session.surface_width(),
            self.session.ticks(),
        )
        .color_at(x, y)
        {
            return color;
        }

        // Brief centered "Hurry Up" sudden-death banner at 40 seconds remaining.
        if self.session.is_hurry_up_banner_active() {
            if let Some(color) = HurryUpBanner::new(
                self.session.surface_width(),
                self.session.surface_height(),
                self.session.ticks(),
            )
            .color_at(x, y)
            {
                return color;
            }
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

    /// Fast scanline renderer producing pixels bit-for-bit identical to [`Self::pixel`] while
    /// hoisting per-row divisions, palette lookups, tile queries, and sprite vertical bounds out
    /// of the inner pixel loop.
    pub(crate) fn sample_row(self, x_start: u32, y: u32, out: &mut [Color]) {
        if out.is_empty() {
            return;
        }
        let ticks = self.session.ticks();
        let design = self.session.map().design();
        let palette = StagePalette::for_design(design);
        let mut span = RowSpan::new(x_start, y, out);

        let has_tunnel = self.paint_terrain_row(&mut span, design, palette, ticks);
        self.paint_sprites_row(&mut span, ticks);
        if has_tunnel {
            self.paint_tunnel_arches_row(&mut span, palette, ticks);
        }
        if let Some(spots) = self.session.spotlights() {
            self.apply_light_zone_row(&mut span, spots);
        }
        self.paint_overlays_row(&mut span, ticks);
    }

    fn paint_terrain_row(
        self,
        span: &mut RowSpan<'_>,
        design: ArenaDesign,
        palette: StagePalette,
        ticks: u32,
    ) -> bool {
        let row = (span.y / TILE_SIZE) as u8;
        let ly = span.y % TILE_SIZE;
        let mut col = (span.x_start / TILE_SIZE) as u8;
        let mut x = span.x_start;
        let mut has_tunnel = false;

        while x < span.x_end() {
            let lx_start = x - u32::from(col) * TILE_SIZE;
            let tile_end = ((u32::from(col) + 1) * TILE_SIZE).min(span.x_end());
            let tile_pos = GridPos::new(col, row);
            if self.session.map().feature(tile_pos) == FloorFeature::TunnelArch {
                has_tunnel = true;
            } else {
                let cell = ArenaCell::at(self.session, tile_pos, design, palette, ticks);
                cell.paint_span(lx_start, ly, span.slice_mut(x, tile_end));
            }
            x = tile_end;
            col += 1;
        }
        has_tunnel
    }

    fn paint_sprites_row(self, span: &mut RowSpan<'_>, ticks: u32) {
        for mb in self.session.moving_bombs().iter().rev().flatten() {
            if !mb.is_high_layer() {
                span.overlay(MovingBombSprite::new(mb, ticks));
            }
        }
        if let Some(mowers) = self.session.lawnmowers() {
            for mower in mowers.iter().rev() {
                span.overlay(LawnmowerSprite::new(mower, ticks));
            }
        }
        for player in self.session.players().iter().rev() {
            span.overlay(PlayerFigure::new(player, ticks));
        }
        for mb in self.session.moving_bombs().iter().rev().flatten() {
            if mb.is_high_layer() {
                span.overlay(MovingBombSprite::new(mb, ticks));
            }
        }
    }

    fn paint_tunnel_arches_row(self, span: &mut RowSpan<'_>, palette: StagePalette, ticks: u32) {
        let row = (span.y / TILE_SIZE) as u8;
        let ly = span.y % TILE_SIZE;
        let mut col = (span.x_start / TILE_SIZE) as u8;
        let mut x = span.x_start;

        while x < span.x_end() {
            let lx_start = x - u32::from(col) * TILE_SIZE;
            let tile_end = ((u32::from(col) + 1) * TILE_SIZE).min(span.x_end());
            let tile_pos = GridPos::new(col, row);
            if self.session.map().feature(tile_pos) == FloorFeature::TunnelArch {
                let arch =
                    TunnelArchTile::new(palette, self.session.flame_at(tile_pos).is_some(), ticks);
                for (i, slot) in span.slice_mut(x, tile_end).iter_mut().enumerate() {
                    *slot = arch.pixel(lx_start + i as u32, ly);
                }
            }
            x = tile_end;
            col += 1;
        }
    }

    fn apply_light_zone_row(self, span: &mut RowSpan<'_>, spots: &[Spotlight; 3]) {
        let row = (span.y / TILE_SIZE) as u8;
        let py = span.y as i32;
        let mut col = (span.x_start / TILE_SIZE) as u8;
        let mut lx = span.x_start - u32::from(col) * TILE_SIZE;

        for (i, slot) in span.pixels.iter_mut().enumerate() {
            let px = (span.x_start + i as u32) as i32;
            *slot =
                self.apply_light_zone_mask_at_tile(*slot, px, py, GridPos::new(col, row), spots);
            lx += 1;
            if lx == TILE_SIZE {
                lx = 0;
                col += 1;
            }
        }
    }

    fn paint_overlays_row(self, span: &mut RowSpan<'_>, ticks: u32) {
        if self.session.is_hurry_up_banner_active() {
            HurryUpBanner::new(
                self.session.surface_width(),
                self.session.surface_height(),
                ticks,
            )
            .paint_row(span);
        }
        CountdownClock::new(
            self.session.round_ms_left(),
            self.session.surface_width(),
            ticks,
        )
        .paint_row(span);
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
        ArenaCell::at(self.session, tile_pos, design, palette, ticks).pixel(lx, ly)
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

    fn apply_light_zone_mask(self, raw: Color, px: i32, py: i32, spots: &[Spotlight; 3]) -> Color {
        let tile = GridPos::new(
            (px / (TILE_SIZE as i32)) as u8,
            (py / (TILE_SIZE as i32)) as u8,
        );
        self.apply_light_zone_mask_at_tile(raw, px, py, tile, spots)
    }

    fn apply_light_zone_mask_at_tile(
        self,
        raw: Color,
        px: i32,
        py: i32,
        tile: GridPos,
        spots: &[Spotlight; 3],
    ) -> Color {
        let mut in_penumbra = false;
        for spot in spots {
            match spot.illumination_at(px, py) {
                2 => return raw,
                1 => in_penumbra = true,
                _ => {}
            }
        }

        // Local tile glow: active flames & ticking bombs illuminate their neighborhood.
        let min_c = tile.col.saturating_sub(2);
        let max_c = (tile.col + 2).min(self.session.map().cols() - 1);
        let min_r = tile.row.saturating_sub(2);
        let max_r = (tile.row + 2).min(self.session.map().rows() - 1);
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
}

/// Mutable horizontal scanline target encapsulating row clipping and sprite overlay blitting.
struct RowSpan<'a> {
    x_start: u32,
    y: u32,
    pixels: &'a mut [Color],
}

impl<'a> RowSpan<'a> {
    fn new(x_start: u32, y: u32, pixels: &'a mut [Color]) -> Self {
        Self { x_start, y, pixels }
    }

    #[inline]
    fn x_end(&self) -> u32 {
        self.x_start.saturating_add(self.pixels.len() as u32)
    }

    #[inline]
    fn slice_mut(&mut self, from_x: u32, to_x: u32) -> &mut [Color] {
        let start = (from_x - self.x_start) as usize;
        let end = (to_x - self.x_start) as usize;
        &mut self.pixels[start..end]
    }

    #[inline]
    fn overlay(&mut self, sprite: impl RowSprite) {
        let py = self.y as i32;
        let Some((min_x, max_x)) = sprite.bounds_x_for_row(py) else {
            return;
        };
        let row_min = self.x_start as i32;
        let row_max = (self.x_end() - 1) as i32;
        let start = min_x.max(row_min);
        let end = max_x.min(row_max);
        for px in start..=end {
            if let Some(color) = sprite.color_at(px, py) {
                self.pixels[(px - row_min) as usize] = color;
            }
        }
    }
}

/// Immutable per-tile snapshot combining terrain, floor shading, and cell-scoped overlays
/// (flames, bombs, crumbling bricks, power-ups, flower sprouts) queried once per tile.
#[derive(Clone, Copy)]
struct ArenaCell {
    pos: GridPos,
    design: ArenaDesign,
    palette: StagePalette,
    tile: Tile,
    feature: FloorFeature,
    shaded: bool,
    effect: CellEffect,
    item: Option<PowerUpKind>,
    sprout: bool,
    ticks: u32,
}

impl ArenaCell {
    #[inline]
    fn at(
        session: &BomberBadgerSession,
        pos: GridPos,
        design: ArenaDesign,
        palette: StagePalette,
        ticks: u32,
    ) -> Self {
        let tile = session.map().tile(pos);
        let feature = session.map().feature(pos);
        let shaded = matches!(tile, Tile::Floor)
            && matches!(feature, FloorFeature::None | FloorFeature::TunnelArch)
            && pos.row > 0
            && matches!(
                session.map().tile(GridPos::new(pos.col, pos.row - 1)),
                Tile::BorderWall | Tile::HardPillar | Tile::SoftBlock
            );
        Self {
            pos,
            design,
            palette,
            tile,
            feature,
            shaded,
            effect: session.effect_at(pos),
            item: session.map().item(pos),
            sprout: session.flower_sprout_at(pos),
            ticks,
        }
    }

    #[inline]
    const fn has_overlay(self) -> bool {
        !matches!(self.effect, CellEffect::Empty) || self.item.is_some() || self.sprout
    }

    #[inline]
    fn overlay_pixel(self, lx: u32, ly: u32) -> Option<Color> {
        match self.effect {
            CellEffect::Empty => {}
            CellEffect::Flame(flame) => {
                if let Some(color) = FlameSprite::new(&flame, self.ticks).color_at(lx, ly) {
                    return Some(color);
                }
            }
            CellEffect::Bomb(bomb) => {
                if let Some(color) = BombSprite::new(&bomb, self.ticks).color_at(lx, ly) {
                    return Some(color);
                }
            }
            CellEffect::Crumble(crumble) => {
                if let Some(color) = CrumbleSprite::new(crumble.remaining_ms()).color_at(lx, ly) {
                    return Some(color);
                }
            }
        }
        if let Some(item) = self.item {
            if let Some(color) = PowerUpSprite::new(item, self.ticks).color_at(lx, ly) {
                return Some(color);
            }
        }
        if self.sprout {
            let dx = (lx as i32) - 10;
            let dy = (ly as i32) - 11;
            if dx.abs() <= 2 && (-2..=3).contains(&dy) {
                return Some(Color::rgb(0x78, 0xF0, 0x58));
            }
        }
        None
    }

    #[inline]
    fn terrain_pixel(self, lx: u32, ly: u32) -> Color {
        match self.tile {
            Tile::BorderWall => BorderTile(self.palette).pixel(lx, ly),
            Tile::HardPillar => PillarTile(self.palette).pixel(lx, ly),
            Tile::SoftBlock => {
                if self.design == ArenaDesign::FlowerZone {
                    FlowerBlockTile::new(self.pos.col, self.pos.row).pixel(lx, ly)
                } else {
                    BrickTile(self.palette).pixel(lx, ly)
                }
            }
            Tile::Floor => match self.feature {
                FloorFeature::SpringPad => SpringPadTile(self.ticks).pixel(lx, ly),
                FloorFeature::Conveyor(dir) => ConveyorTile::new(dir, self.ticks).pixel(lx, ly),
                FloorFeature::WarpPad(id) => WarpPadTile::new(id, self.ticks).pixel(lx, ly),
                FloorFeature::None | FloorFeature::TunnelArch => {
                    let floor = if self.shaded {
                        FloorTile::shaded(self.palette, self.pos.col, self.pos.row)
                    } else {
                        FloorTile::sunlit(self.palette, self.pos.col, self.pos.row)
                    };
                    floor.pixel(lx, ly)
                }
            },
        }
    }

    #[inline]
    fn pixel(self, lx: u32, ly: u32) -> Color {
        self.overlay_pixel(lx, ly)
            .unwrap_or_else(|| self.terrain_pixel(lx, ly))
    }

    #[inline]
    fn paint_span(self, lx_start: u32, ly: u32, dst: &mut [Color]) {
        if self.has_overlay() {
            for (i, slot) in dst.iter_mut().enumerate() {
                *slot = self.pixel(lx_start + i as u32, ly);
            }
        } else {
            for (i, slot) in dst.iter_mut().enumerate() {
                *slot = self.terrain_pixel(lx_start + i as u32, ly);
            }
        }
    }
}

/// Immutable 5×7 monochrome bitmap glyph (MSB = left column bit 4).
#[derive(Clone, Copy)]
struct Glyph5x7([u8; 7]);

impl Glyph5x7 {
    #[inline]
    const fn is_lit(self, col: u32, row: u32) -> bool {
        col < 5 && row < 7 && ((self.0[row as usize] >> (4 - col)) & 1) != 0
    }
}

/// Crisp 5×7 bitmap font for digits `'0'..='9'`.
const DIGIT_GLYPHS: [Glyph5x7; 10] = [
    Glyph5x7([
        0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
    ]), // 0
    Glyph5x7([
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ]), // 1
    Glyph5x7([
        0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
    ]), // 2
    Glyph5x7([
        0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
    ]), // 3
    Glyph5x7([
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ]), // 4
    Glyph5x7([
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ]), // 5
    Glyph5x7([
        0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
    ]), // 6
    Glyph5x7([
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ]), // 7
    Glyph5x7([
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ]), // 8
    Glyph5x7([
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
    ]), // 9
];

/// Crisp 5×7 bitmap glyphs for the `"Hurry Up"` sudden-death banner (8 characters).
const HURRY_UP_GLYPHS: [Glyph5x7; 8] = [
    // H
    Glyph5x7([
        0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
    ]),
    // u
    Glyph5x7([
        0b00000, 0b00000, 0b10001, 0b10001, 0b10001, 0b10011, 0b01101,
    ]),
    // r
    Glyph5x7([
        0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000,
    ]),
    // r
    Glyph5x7([
        0b00000, 0b00000, 0b10110, 0b11001, 0b10000, 0b10000, 0b10000,
    ]),
    // y
    Glyph5x7([
        0b00000, 0b00000, 0b10001, 0b10001, 0b01111, 0b00001, 0b01110,
    ]),
    // space
    Glyph5x7([
        0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
    ]),
    // U
    Glyph5x7([
        0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
    ]),
    // p
    Glyph5x7([
        0b00000, 0b00000, 0b11110, 0b10001, 0b11110, 0b10000, 0b10000,
    ]),
];

/// Top-centered `MM:SS` countdown scoreboard plaque embedded in the top arena border.
#[derive(Clone, Copy)]
struct CountdownClock {
    round_ms_left: u32,
    surface_width: u32,
    ticks: u32,
}

impl CountdownClock {
    const WIDTH: u32 = 44;
    const TOP: u32 = 3;
    const BOTTOM: u32 = 15;
    const TEXT_PAD_X: u32 = 7;
    const TEXT_PAD_Y: u32 = 3;

    #[must_use]
    const fn new(round_ms_left: u32, surface_width: u32, ticks: u32) -> Self {
        Self {
            round_ms_left,
            surface_width,
            ticks,
        }
    }

    #[must_use]
    const fn text_lit(self, gx: u32, gy: u32) -> bool {
        if gx >= 30 || gy >= 7 {
            return false;
        }
        let total_secs = self.round_ms_left.div_ceil(1000);
        let raw_mins = total_secs / 60;
        let mins = if raw_mins > 99 { 99 } else { raw_mins as usize };
        let secs = (total_secs % 60) as usize;
        match gx {
            0..=4 => DIGIT_GLYPHS[mins / 10].is_lit(gx, gy),
            7..=11 => DIGIT_GLYPHS[mins % 10].is_lit(gx - 7, gy),
            14..=15 => gy == 1 || gy == 2 || gy == 4 || gy == 5,
            18..=22 => DIGIT_GLYPHS[secs / 10].is_lit(gx - 18, gy),
            25..=29 => DIGIT_GLYPHS[secs % 10].is_lit(gx - 25, gy),
            _ => false,
        }
    }

    #[must_use]
    const fn color_at(self, x: u32, y: u32) -> Option<Color> {
        let left = self.surface_width.saturating_sub(Self::WIDTH) / 2;
        let right = left + Self::WIDTH - 1;
        if y < Self::TOP || y > Self::BOTTOM || x < left || x > right {
            return None;
        }
        let urgent = self.round_ms_left <= HURRY_UP_TRIGGER_MS;
        let flash = ((self.ticks / 10) & 1) == 0;
        if y == Self::TOP || y == Self::BOTTOM || x == left || x == right {
            return Some(if urgent && flash {
                FLAME_OUTER
            } else {
                CLOCK_BORDER
            });
        }

        let tx = left + Self::TEXT_PAD_X;
        let ty = Self::TOP + Self::TEXT_PAD_Y;
        if x >= tx && y >= ty && self.text_lit(x - tx, y - ty) {
            return Some(if !urgent {
                CLOCK_TEXT
            } else if flash {
                FLAME_OUTER
            } else {
                ACCENT_GOLD
            });
        }
        Some(CLOCK_BG)
    }

    fn paint_row(self, span: &mut RowSpan<'_>) {
        if span.y < Self::TOP || span.y > Self::BOTTOM {
            return;
        }
        let left = self.surface_width.saturating_sub(Self::WIDTH) / 2;
        let right = left + Self::WIDTH - 1;
        let start = left.max(span.x_start);
        let end = right.min(span.x_end() - 1);
        for x in start..=end {
            if let Some(color) = self.color_at(x, span.y) {
                span.pixels[(x - span.x_start) as usize] = color;
            }
        }
    }
}

/// Centered `"Hurry Up"` sudden-death banner briefly overlaid at 40 seconds remaining.
#[derive(Clone, Copy)]
struct HurryUpBanner {
    surface_width: u32,
    surface_height: u32,
    ticks: u32,
}

impl HurryUpBanner {
    const WIDTH: u32 = 118;
    const HEIGHT: u32 = 28;
    const TEXT_PAD_X: u32 = 12;
    const TEXT_PAD_Y: u32 = 7;
    const CHAR_PITCH: u32 = 12;
    const TEXT_W: u32 = 8 * Self::CHAR_PITCH - 2;
    const TEXT_H: u32 = 14;

    #[must_use]
    const fn new(surface_width: u32, surface_height: u32, ticks: u32) -> Self {
        Self {
            surface_width,
            surface_height,
            ticks,
        }
    }

    #[must_use]
    const fn text_lit(gx: u32, gy: u32) -> bool {
        if gx >= Self::TEXT_W || gy >= Self::TEXT_H {
            return false;
        }
        let char_idx = (gx / Self::CHAR_PITCH) as usize;
        let in_char = gx % Self::CHAR_PITCH;
        if char_idx >= HURRY_UP_GLYPHS.len() || in_char >= 10 {
            return false;
        }
        HURRY_UP_GLYPHS[char_idx].is_lit(in_char / 2, gy / 2)
    }

    #[must_use]
    const fn color_at(self, x: u32, y: u32) -> Option<Color> {
        let left = self.surface_width.saturating_sub(Self::WIDTH) / 2;
        let right = left + Self::WIDTH - 1;
        let top = self.surface_height.saturating_sub(Self::HEIGHT) / 2;
        let bottom = top + Self::HEIGHT - 1;
        if x < left || x > right || y < top || y > bottom {
            return None;
        }
        let lx = x - left;
        let ly = y - top;
        let pulse = ((self.ticks / 6) & 1) == 0;
        if lx < 2 || lx >= Self::WIDTH - 2 || ly < 2 || ly >= Self::HEIGHT - 2 {
            return Some(if pulse { ACCENT_GOLD } else { FLAME_OUTER });
        }

        let tx = left + Self::TEXT_PAD_X;
        let ty = top + Self::TEXT_PAD_Y;
        if x >= tx && y >= ty && Self::text_lit(x - tx, y - ty) {
            return Some(if pulse { ACCENT_GOLD } else { FLAME_CORE });
        }
        if x > tx && y > ty && Self::text_lit(x - tx - 1, y - ty - 1) {
            return Some(SHADOW_DARK);
        }
        Some(HURRY_BANNER_BG)
    }

    fn paint_row(self, span: &mut RowSpan<'_>) {
        let top = self.surface_height.saturating_sub(Self::HEIGHT) / 2;
        let bottom = top + Self::HEIGHT - 1;
        if span.y < top || span.y > bottom {
            return;
        }
        let left = self.surface_width.saturating_sub(Self::WIDTH) / 2;
        let right = left + Self::WIDTH - 1;
        let start = left.max(span.x_start);
        let end = right.min(span.x_end() - 1);
        for x in start..=end {
            if let Some(color) = self.color_at(x, span.y) {
                span.pixels[(x - span.x_start) as usize] = color;
            }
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
