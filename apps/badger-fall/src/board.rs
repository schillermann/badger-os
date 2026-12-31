//! Zero-heap 10×20 falling-block well, collision checks, ghost projection, and row-clearing
//! logic for Badger Fall (`#![no_std]`, `#![forbid(unsafe_code)]`).

use crate::piece::{ActivePiece, PieceKind};

/// Width of the playable well in cells.
pub const WELL_COLS: usize = 10;
/// Height of the playable well in cells.
pub const WELL_ROWS: usize = 20;
/// Pixel size of one playfield cell (power of two for fast shift math).
pub const TILE_SIZE: u32 = 16;

/// Native gameplay surface width in pixels (`12 + 160 + 8 + 68 + 8 = 256`).
pub const SURFACE_WIDTH: u32 = 256;
/// Native gameplay surface height in pixels (`8 + 320 + 8 = 336`).
pub const SURFACE_HEIGHT: u32 = 336;

/// Left pixel coordinate of the 10×20 playfield well inside the surface.
pub const WELL_ORIGIN_X: u32 = 12;
/// Top pixel coordinate of the 10×20 playfield well inside the surface.
pub const WELL_ORIGIN_Y: u32 = 8;
/// Pixel width of the 10×20 playfield well (`160`).
pub const WELL_PIXEL_WIDTH: u32 = (WELL_COLS as u32) * TILE_SIZE;
/// Pixel height of the 10×20 playfield well (`320`).
pub const WELL_PIXEL_HEIGHT: u32 = (WELL_ROWS as u32) * TILE_SIZE;

/// Wall-kick offsets tried in order when rotating a piece near walls or stacked blocks.
pub const WALL_KICKS: [(i8, i8); 6] = [(0, 0), (-1, 0), (1, 0), (-2, 0), (2, 0), (0, -1)];

/// Occupancy state of one playfield cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// Empty cell.
    Empty,
    /// Locked block belonging to a specific [`PieceKind`].
    Filled(PieceKind),
}

impl Cell {
    /// Returns `true` when this cell is occupied by a locked block.
    #[must_use]
    pub const fn is_filled(self) -> bool {
        matches!(self, Self::Filled(_))
    }
}

/// Zero-heap 10×20 playfield well storing locked polyomino cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Playfield {
    cells: [[Cell; WELL_COLS]; WELL_ROWS],
}

impl Playfield {
    /// Creates an empty 10×20 playfield.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            cells: [[Cell::Empty; WELL_COLS]; WELL_ROWS],
        }
    }

    /// Reads the cell at `(col, row)`, returning [`Cell::Empty`] when out of bounds.
    #[must_use]
    pub const fn cell_at(&self, col: usize, row: usize) -> Cell {
        if col < WELL_COLS && row < WELL_ROWS {
            self.cells[row][col]
        } else {
            Cell::Empty
        }
    }

    /// Sets a specific cell (test-only helper for deterministic row-clear setups).
    #[cfg(test)]
    pub(crate) fn set_cell(&mut self, col: usize, row: usize, cell: Cell) {
        if col < WELL_COLS && row < WELL_ROWS {
            self.cells[row][col] = cell;
        }
    }

    /// Returns `true` if every cell of `piece` lies within horizontal/bottom bounds and does not
    /// overlap any locked block (cells above row `0` are allowed during top-of-well spawning).
    #[must_use]
    pub fn fits(&self, piece: ActivePiece) -> bool {
        for cell in piece.cells() {
            if cell.col() < 0 || cell.col() >= WELL_COLS as i8 || cell.row() >= WELL_ROWS as i8 {
                return false;
            }
            if cell.row() >= 0 && self.cells[cell.row() as usize][cell.col() as usize].is_filled() {
                return false;
            }
        }
        true
    }

    /// Attempts to rotate `piece` to `target_rot` using [`WALL_KICKS`], returning the first fitting
    /// placement.
    #[must_use]
    pub fn try_rotate(
        &self,
        piece: ActivePiece,
        target_rot: crate::piece::Rotation,
    ) -> Option<ActivePiece> {
        let rotated = piece.rotated(target_rot);
        for &(dc, dr) in &WALL_KICKS {
            let candidate = rotated.shifted(dc, dr);
            if self.fits(candidate) {
                return Some(candidate);
            }
        }
        None
    }

    /// Projects `piece` straight down to its lowest valid resting position (ghost shadow).
    #[must_use]
    pub fn ghost_piece(&self, piece: ActivePiece) -> ActivePiece {
        let mut cur = piece;
        loop {
            let next = cur.shifted(0, 1);
            if self.fits(next) {
                cur = next;
            } else {
                return cur;
            }
        }
    }

    /// Locks `piece` into the playfield; returns `true` if all cells landed inside the visible well
    /// (`row >= 0`), or `false` if any cell locked above the top boundary (top-out).
    pub fn lock_piece(&mut self, piece: ActivePiece) -> bool {
        let mut all_visible = true;
        for cell in piece.cells() {
            if cell.row() < 0 {
                all_visible = false;
                continue;
            }
            let c = cell.col() as usize;
            let r = cell.row() as usize;
            if c < WELL_COLS && r < WELL_ROWS {
                self.cells[r][c] = Cell::Filled(piece.kind());
            }
        }
        all_visible
    }

    /// Returns a 20-bit bitmask where bit `r` is set iff row `r` is completely filled.
    #[must_use]
    pub fn find_full_rows(&self) -> u32 {
        let mut mask = 0u32;
        for (r, row) in self.cells.iter().enumerate() {
            if row.iter().all(|c| c.is_filled()) {
                mask |= 1u32 << r;
            }
        }
        mask
    }

    /// Removes all rows marked in `mask`, collapses upper rows downward, and returns the count
    /// of cleared rows (`0..=4`).
    pub fn clear_rows(&mut self, mask: u32) -> u8 {
        if mask == 0 {
            return 0;
        }
        let mut write_row = WELL_ROWS;
        let mut cleared = 0u8;
        for read_row in (0..WELL_ROWS).rev() {
            if (mask & (1u32 << read_row)) != 0 {
                cleared = cleared.saturating_add(1);
            } else {
                write_row -= 1;
                self.cells[write_row] = self.cells[read_row];
            }
        }
        for row in self.cells.iter_mut().take(write_row) {
            *row = [Cell::Empty; WELL_COLS];
        }
        cleared
    }
}

impl Default for Playfield {
    fn default() -> Self {
        Self::empty()
    }
}
