//! Synthwave arena border, indigo grid backdrop, and connected neon ribbon trail cells.

use badger_compositor::Color;

use crate::arena::{
    player_palette, Arena, CellState, ARENA_COLS, ARENA_ROWS, CELL_SIZE, SURFACE_HEIGHT,
    SURFACE_WIDTH,
};

const BORDER_BRIGHT: Color = Color::rgb(0x38, 0xD8, 0xFF);
const BORDER_GLOW: Color = Color::rgb(0x18, 0x4A, 0x82);
const GRID_MAJOR: Color = Color::rgb(0x18, 0x16, 0x42);
const GRID_MINOR_DOT: Color = Color::rgb(0x13, 0x12, 0x34);

/// Two-pixel glowing neon arena frame bordering the `320×240` playfield.
pub(super) struct ArenaBorder;

impl ArenaBorder {
    pub(super) fn sample(&self, x: u32, y: u32) -> Option<Color> {
        if x == 0 || x + 1 == SURFACE_WIDTH || y == 0 || y + 1 == SURFACE_HEIGHT {
            return Some(BORDER_BRIGHT);
        }
        if x == 1 || x + 2 == SURFACE_WIDTH || y == 1 || y + 2 == SURFACE_HEIGHT {
            return Some(BORDER_GLOW);
        }
        None
    }
}

/// Deep synthwave indigo backdrop with subtle vertical tint and glowing gridlines.
pub(super) struct SynthwaveBackdrop;

impl SynthwaveBackdrop {
    pub(super) fn sample(&self, x: u32, y: u32) -> Color {
        if x.is_multiple_of(20) || y.is_multiple_of(20) {
            return GRID_MAJOR;
        }
        if x.is_multiple_of(CELL_SIZE) && y.is_multiple_of(CELL_SIZE) {
            return GRID_MINOR_DOT;
        }
        let grad = (y / 30) as u8;
        Color::rgb(0x07 + (grad / 2), 0x05 + (grad / 4), 0x16 + grad)
    }
}

/// Glowing connected neon ribbon pixel inside a `5×5` arena trail cell.
pub(super) struct TrailCell<'a> {
    arena: &'a Arena,
    col: usize,
    row: usize,
    owner: u8,
}

impl<'a> TrailCell<'a> {
    pub(super) const fn new(arena: &'a Arena, col: usize, row: usize, owner: u8) -> Self {
        Self {
            arena,
            col,
            row,
            owner,
        }
    }

    pub(super) fn sample(&self, lx: u32, ly: u32) -> Color {
        let pal = player_palette(self.owner);
        let same_left =
            self.col > 0 && self.arena.cell(self.col - 1, self.row) == CellState::Trail(self.owner);
        let same_right = self.col + 1 < ARENA_COLS
            && self.arena.cell(self.col + 1, self.row) == CellState::Trail(self.owner);
        let same_up =
            self.row > 0 && self.arena.cell(self.col, self.row - 1) == CellState::Trail(self.owner);
        let same_down = self.row + 1 < ARENA_ROWS
            && self.arena.cell(self.col, self.row + 1) == CellState::Trail(self.owner);

        // Bright white-tinted 1px core along the connected ribbon centerline.
        let on_core = (lx == 2 && ly == 2)
            || (ly == 2 && lx < 2 && same_left)
            || (ly == 2 && lx > 2 && same_right)
            || (lx == 2 && ly < 2 && same_up)
            || (lx == 2 && ly > 2 && same_down);
        if on_core {
            return pal.core;
        }

        // Saturated neon body (3×3 interior plus bridges into connected neighbors).
        let in_body = ((1..=3).contains(&lx) && (1..=3).contains(&ly))
            || (lx == 0 && (1..=3).contains(&ly) && same_left)
            || (lx == 4 && (1..=3).contains(&ly) && same_right)
            || (ly == 0 && (1..=3).contains(&lx) && same_up)
            || (ly == 4 && (1..=3).contains(&lx) && same_down);
        if in_body {
            return pal.neon;
        }

        // Soft outer neon halo around the ribbon.
        pal.glow
    }
}
