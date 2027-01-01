//! Zero-allocation procedural [`MediaSurfaceSource`] surface for [`BadgerMazeSession`]
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).
//!
//! Computes every maze and actor pixel on the fly using power-of-two tile math (`TILE_SIZE = 16`,
//! shift by `4`) with zero framebuffer RAM overhead, and delegates declarative [`GameHud`]
//! publication to [`MazeHud`].

mod sprites;

use badger_compositor::{Color, GameHud, MediaSurfaceSource};

use crate::engine::{BadgerMazeSession, GamePhase};
use crate::gamepad_sketch::{GamepadSketch, GAMEPAD_SURFACE_ID};
use crate::hud::MazeHud;
use crate::maze::{
    MazeLayout, Tile, FRUIT_TILE, MAZE_COLS, MAZE_ROWS, SURFACE_HEIGHT, SURFACE_WIDTH,
};

use self::sprites::{BonusCherry, FrightPalette, MazeBug, PlayerActor};

/// Stable ADR-001 [`badger_compositor::UiNode::MediaSurface`] identifier for Badger Maze (`"PACM"`).
pub const BADGER_MAZE_SURFACE_ID: u32 = 0x5041_434D;

pub(super) const BG_COLOR: Color = Color::rgb(8, 10, 22);
const WALL_BORDER: Color = Color::rgb(42, 104, 255);
const WALL_BORDER_FLASH: Color = Color::rgb(228, 240, 255);
const WALL_FILL: Color = Color::rgb(13, 24, 70);
const GATE_COLOR: Color = Color::rgb(255, 168, 214);
const DOT_COLOR: Color = Color::rgb(255, 224, 178);
const POWER_COLOR: Color = Color::rgb(255, 244, 196);

impl MediaSurfaceSource for BadgerMazeSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id == GAMEPAD_SURFACE_ID {
            return GamepadSketch::new(self.language()).sample(x, y);
        }
        if surface_id != BADGER_MAZE_SURFACE_ID
            || x >= u32::from(SURFACE_WIDTH)
            || y >= u32::from(SURFACE_HEIGHT)
        {
            return BG_COLOR;
        }

        let px = x as i16;
        let py = y as i16;
        MazeActors::new(self)
            .sample(px, py)
            .unwrap_or_else(|| MazeField::new(self).sample(TilePixel::from_surface(x, y)))
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id == GAMEPAD_SURFACE_ID {
            let sketch = GamepadSketch::new(self.language());
            for (i, slot) in out.iter_mut().enumerate() {
                *slot = sketch.sample(x_start.saturating_add(i as u32), y);
            }
            return;
        }
        if surface_id != BADGER_MAZE_SURFACE_ID || y >= u32::from(SURFACE_HEIGHT) {
            out.fill(BG_COLOR);
            return;
        }

        let valid_len = (u32::from(SURFACE_WIDTH).saturating_sub(x_start) as usize).min(out.len());
        if valid_len < out.len() {
            out[valid_len..].fill(BG_COLOR);
        }
        if valid_len == 0 {
            return;
        }

        let row_out = &mut out[..valid_len];
        let x0 = x_start as usize;
        let x_end = x0 + valid_len;

        MazeField::new(self).fill_row(x0, x_end, y, row_out);
        MazeActors::new(self).overlay_row(x0, x_end, y as i16, row_out);
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id == BADGER_MAZE_SURFACE_ID {
            Some(MazeHud::new(self).game_hud())
        } else {
            None
        }
    }
}

/// Cohesive tile + local-pixel coordinate inside the 19×21 maze grid.
#[derive(Clone, Copy)]
struct TilePixel {
    col: usize,
    row: usize,
    lx: u8,
    ly: u8,
}

impl TilePixel {
    const fn from_surface(x: u32, y: u32) -> Self {
        Self {
            col: (x >> 4) as usize,
            row: (y >> 4) as usize,
            lx: (x & 15) as u8,
            ly: (y & 15) as u8,
        }
    }
}

/// Active player and ghost actors projected over the maze playfield.
#[derive(Clone, Copy)]
struct MazeActors<'a> {
    session: &'a BadgerMazeSession,
}

impl<'a> MazeActors<'a> {
    const fn new(session: &'a BadgerMazeSession) -> Self {
        Self { session }
    }

    fn sample(&self, px: i16, py: i16) -> Option<Color> {
        let tick = self.session.tick_counter();
        let fright = FrightPalette::for_timer(self.session.frightened_ticks(), tick);

        for ghost in self.session.ghosts() {
            if let Some(c) = MazeBug::new(*ghost, tick, fright).sample(px, py) {
                return Some(c);
            }
        }

        if !matches!(
            self.session.phase(),
            GamePhase::NameEntry | GamePhase::GameOver
        ) {
            if let Some(c) = PlayerActor::new(self.session).sample(px, py) {
                return Some(c);
            }
        }

        None
    }

    fn overlay_row(&self, x0: usize, x_end: usize, py: i16, row_out: &mut [Color]) {
        // Sparse actor overlay: only test actors whose 15-pixel vertical bounding box overlaps
        // this scanline (in reverse priority order: player first, then ghosts 3..=0, matching
        // `MazeActors::sample`'s ghosts 0..4 > player priority).
        if !matches!(
            self.session.phase(),
            GamePhase::NameEntry | GamePhase::GameOver
        ) {
            let cx = self.session.player_pos().x();
            let cy = self.session.player_pos().y();
            if (py - cy).abs() <= 7 {
                let ax0 = (cx - 7).max(x0 as i16) as usize;
                let ax1 = (cx + 8).min(x_end as i16);
                if (ax0 as i16) < ax1 {
                    let player = PlayerActor::new(self.session);
                    for px in ax0..(ax1 as usize) {
                        if let Some(c) = player.sample(px as i16, py) {
                            row_out[px - x0] = c;
                        }
                    }
                }
            }
        }

        let tick = self.session.tick_counter();
        let fright = FrightPalette::for_timer(self.session.frightened_ticks(), tick);
        for ghost in self.session.ghosts().iter().rev() {
            let cx = ghost.pos().x();
            let cy = ghost.pos().y();
            if (py - cy).abs() <= 7 {
                let ax0 = (cx - 7).max(x0 as i16) as usize;
                let ax1 = (cx + 8).min(x_end as i16);
                if (ax0 as i16) < ax1 {
                    let bug = MazeBug::new(*ghost, tick, fright);
                    for px in ax0..(ax1 as usize) {
                        if let Some(c) = bug.sample(px as i16, py) {
                            row_out[px - x0] = c;
                        }
                    }
                }
            }
        }
    }
}

/// Static maze walls, ghost gate, pellets, power pills, and bonus fruit layer.
#[derive(Clone, Copy)]
struct MazeField<'a> {
    session: &'a BadgerMazeSession,
    layout: MazeLayout,
}

impl<'a> MazeField<'a> {
    const fn new(session: &'a BadgerMazeSession) -> Self {
        Self {
            session,
            layout: MazeLayout::new(),
        }
    }

    fn wall_border(&self) -> Color {
        if matches!(self.session.phase(), GamePhase::LevelClear { .. })
            && ((self.session.tick_counter() / 6) & 1) == 0
        {
            WALL_BORDER_FLASH
        } else {
            WALL_BORDER
        }
    }

    fn power_radius_sq(&self) -> i16 {
        if ((self.session.tick_counter() / 8) & 1) == 0 {
            24
        } else {
            15
        }
    }

    fn sample(&self, tp: TilePixel) -> Color {
        match self.layout.tile_at(tp.col, tp.row) {
            Tile::Wall => {
                MazeWall::new(self.layout, tp.col, tp.row, self.wall_border()).sample(tp.lx, tp.ly)
            }
            Tile::GhostGate => {
                if (6..=9).contains(&tp.ly) {
                    GATE_COLOR
                } else {
                    BG_COLOR
                }
            }
            _ => {
                if self.session.fruit().is_some()
                    && tp.col == FRUIT_TILE.col() as usize
                    && tp.row == FRUIT_TILE.row() as usize
                {
                    if let Some(c) = BonusCherry.sample(tp.lx, tp.ly) {
                        return c;
                    }
                }
                if self.session.pellets().has_power(tp.col, tp.row) {
                    let dx = (tp.lx as i16) - 8;
                    let dy = (tp.ly as i16) - 8;
                    if dx * dx + dy * dy <= self.power_radius_sq() {
                        return POWER_COLOR;
                    }
                } else if self.session.pellets().has_dot(tp.col, tp.row)
                    && (6..=9).contains(&tp.lx)
                    && (6..=9).contains(&tp.ly)
                {
                    return DOT_COLOR;
                }
                BG_COLOR
            }
        }
    }

    fn fill_row(&self, x0: usize, x_end: usize, y: u32, row_out: &mut [Color]) {
        let row = (y >> 4) as usize;
        let ly = (y & 15) as u8;
        let wall_border = self.wall_border();
        let has_fruit_row = self.session.fruit().is_some() && row == FRUIT_TILE.row() as usize;
        let fruit_col = FRUIT_TILE.col() as usize;
        let power_radius_sq = self.power_radius_sq();

        // Tile-span maze fill: compute wall neighbor flags once per 16-pixel tile instead of
        // 16 times per tile, and fill uniform interior spans directly.
        let mut x = x0;
        while x < x_end {
            let col = x >> 4;
            let lx_start = x & 15;
            let tile_end = ((col + 1) << 4).min(x_end);
            let dst = &mut row_out[x - x0..tile_end - x0];

            match self.layout.tile_at(col, row) {
                Tile::Wall => {
                    MazeWall::new(self.layout, col, row, wall_border).fill_span(lx_start, ly, dst);
                }
                Tile::GhostGate => {
                    dst.fill(if (6..=9).contains(&ly) {
                        GATE_COLOR
                    } else {
                        BG_COLOR
                    });
                }
                _ => {
                    dst.fill(BG_COLOR);
                    if self.session.pellets().has_power(col, row) {
                        let dy = i16::from(ly) - 8;
                        let rem = power_radius_sq - dy * dy;
                        if rem >= 0 {
                            for (i, slot) in dst.iter_mut().enumerate() {
                                let dx = ((lx_start + i) as i16) - 8;
                                if dx * dx <= rem {
                                    *slot = POWER_COLOR;
                                }
                            }
                        }
                    } else if self.session.pellets().has_dot(col, row) && (6..=9).contains(&ly) {
                        let d0 = 6usize.saturating_sub(lx_start);
                        let d1 = 10usize.saturating_sub(lx_start).min(dst.len());
                        if d0 < d1 {
                            dst[d0..d1].fill(DOT_COLOR);
                        }
                    }
                    if has_fruit_row && col == fruit_col {
                        for (i, slot) in dst.iter_mut().enumerate() {
                            if let Some(c) = BonusCherry.sample((lx_start + i) as u8, ly) {
                                *slot = c;
                            }
                        }
                    }
                }
            }
            x = tile_end;
        }
    }
}

/// Neighbor-aware 16×16 maze wall tile with neon corridor borders and inner corners.
#[derive(Clone, Copy)]
struct MazeWall {
    layout: MazeLayout,
    col: usize,
    row: usize,
    border_color: Color,
}

impl MazeWall {
    const fn new(layout: MazeLayout, col: usize, row: usize, border_color: Color) -> Self {
        Self {
            layout,
            col,
            row,
            border_color,
        }
    }

    fn sample(self, lx: u8, ly: u8) -> Color {
        let c = self.col as isize;
        let r = self.row as isize;
        let left_open = self.layout.is_open(c - 1, r);
        let right_open = self.layout.is_open(c + 1, r);
        let up_open = self.layout.is_open(c, r - 1);
        let down_open = self.layout.is_open(c, r + 1);

        let on_border = (left_open && lx <= 2)
            || (right_open && lx >= 13)
            || (up_open && ly <= 2)
            || (down_open && ly >= 13);

        let outer_rim = (self.col == 0 && lx <= 1)
            || (self.col + 1 == MAZE_COLS && lx >= 14)
            || (self.row == 0 && ly <= 1)
            || (self.row + 1 == MAZE_ROWS && ly >= 14);

        let inner_corner =
            (!left_open && !up_open && self.layout.is_open(c - 1, r - 1) && lx <= 2 && ly <= 2)
                || (!right_open
                    && !up_open
                    && self.layout.is_open(c + 1, r - 1)
                    && lx >= 13
                    && ly <= 2)
                || (!left_open
                    && !down_open
                    && self.layout.is_open(c - 1, r + 1)
                    && lx <= 2
                    && ly >= 13)
                || (!right_open
                    && !down_open
                    && self.layout.is_open(c + 1, r + 1)
                    && lx >= 13
                    && ly >= 13);

        if on_border || outer_rim || inner_corner {
            self.border_color
        } else {
            WALL_FILL
        }
    }

    fn fill_span(self, lx_start: usize, ly: u8, dst: &mut [Color]) {
        let c = self.col as isize;
        let r = self.row as isize;
        let left_open = self.layout.is_open(c - 1, r);
        let right_open = self.layout.is_open(c + 1, r);
        let up_open = self.layout.is_open(c, r - 1);
        let down_open = self.layout.is_open(c, r + 1);

        let full_row_border = (up_open && ly <= 2)
            || (down_open && ly >= 13)
            || (self.row == 0 && ly <= 1)
            || (self.row + 1 == MAZE_ROWS && ly >= 14);
        if full_row_border {
            dst.fill(self.border_color);
            return;
        }

        dst.fill(WALL_FILL);

        let left_inner = (!left_open && !up_open && ly <= 2 && self.layout.is_open(c - 1, r - 1))
            || (!left_open && !down_open && ly >= 13 && self.layout.is_open(c - 1, r + 1));
        let left_border_w = if left_open || left_inner {
            3usize
        } else if self.col == 0 {
            2usize
        } else {
            0usize
        };
        if left_border_w > lx_start {
            let count = (left_border_w - lx_start).min(dst.len());
            dst[..count].fill(self.border_color);
        }

        let right_inner = (!right_open && !up_open && ly <= 2 && self.layout.is_open(c + 1, r - 1))
            || (!right_open && !down_open && ly >= 13 && self.layout.is_open(c + 1, r + 1));
        let right_border_start = if right_open || right_inner {
            13usize
        } else if self.col + 1 == MAZE_COLS {
            14usize
        } else {
            16usize
        };
        if right_border_start < 16 {
            let r0 = right_border_start.saturating_sub(lx_start);
            if r0 < dst.len() {
                dst[r0..].fill(self.border_color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maze::{SURFACE_HEIGHT, SURFACE_WIDTH};

    #[test]
    fn sample_row_matches_pixel_sample_bit_for_bit() {
        let mut session = BadgerMazeSession::new();
        // Advance past Ready into active Playing phase with moving actors.
        for _ in 0..80 {
            let _ = session.step_tick();
        }
        let mut row_buf = [BG_COLOR; SURFACE_WIDTH as usize];
        for y in 0..u32::from(SURFACE_HEIGHT) {
            session.sample_row(BADGER_MAZE_SURFACE_ID, 0, y, &mut row_buf);
            for (x, &got) in row_buf.iter().enumerate() {
                let expected = session.sample(BADGER_MAZE_SURFACE_ID, x as u32, y);
                assert_eq!(got, expected, "mismatch at ({x}, {y})");
            }
        }

        // Also verify sub-row offset slicing.
        let mut sub_buf = [BG_COLOR; 113];
        for y in (0..u32::from(SURFACE_HEIGHT)).step_by(7) {
            session.sample_row(BADGER_MAZE_SURFACE_ID, 23, y, &mut sub_buf);
            for (i, &got) in sub_buf.iter().enumerate() {
                let x = 23 + i as u32;
                let expected = session.sample(BADGER_MAZE_SURFACE_ID, x, y);
                assert_eq!(got, expected, "sub-row mismatch at ({x}, {y})");
            }
        }
    }
}
