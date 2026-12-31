//! Zero-allocation procedural [`MediaSurfaceSource`] renderer and declarative [`GameHud`]
//! publisher for [`BadgerFallSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, GlyphMap, HudOverlay, HudText, MediaSurfaceSource, UppercaseAsciiGlyphs,
};

use crate::board::{
    Cell, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE, WELL_COLS, WELL_ORIGIN_X, WELL_ORIGIN_Y,
    WELL_PIXEL_HEIGHT, WELL_PIXEL_WIDTH, WELL_ROWS,
};
use crate::engine::{BadgerFallSession, GamePhase};
use crate::piece::{PieceKind, Rotation, TilePalette};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Fall (`"BFAL"`).
pub const BADGER_FALL_SURFACE_ID: u32 = 0x4246_414C;

const BG_OUTER: Color = Color::rgb(0x0A, 0x0E, 0x18);
const WELL_BG: Color = Color::rgb(0x0D, 0x12, 0x20);
const WELL_GRID: Color = Color::rgb(0x16, 0x1E, 0x32);
const FRAME_LIGHT: Color = Color::rgb(0x4A, 0x62, 0x8A);
const FRAME_MID: Color = Color::rgb(0x28, 0x38, 0x54);
const FRAME_DARK: Color = Color::rgb(0x14, 0x1C, 0x2C);
const PANEL_BG: Color = Color::rgb(0x10, 0x16, 0x26);
const PANEL_BORDER: Color = Color::rgb(0x2C, 0x40, 0x62);
const ACCENT_CYAN: Color = Color::rgb(0x28, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x1E);
const LABEL_TEXT: Color = Color::rgb(0xB8, 0xCA, 0xE6);
const GAME_OVER_RED: Color = Color::rgb(0xFF, 0x44, 0x44);
const FLASH_WHITE: Color = Color::rgb(0xF0, 0xFC, 0xFF);

const DIMMED_PALETTE: TilePalette = TilePalette::new(
    Color::rgb(0x4A, 0x56, 0x6A),
    Color::rgb(0x6E, 0x7C, 0x92),
    Color::rgb(0x28, 0x30, 0x3E),
);

const SIDE_X0: u32 = 182;
const SIDE_X1: u32 = 248;

const NEXT_BOX_Y0: u32 = 24;
const NEXT_BOX_Y1: u32 = 138;

const HOLD_BOX_Y0: u32 = 162;
const HOLD_BOX_Y1: u32 = 224;

const BADGE_BOX_Y0: u32 = 242;
const BADGE_BOX_Y1: u32 = 328;

impl MediaSurfaceSource for BadgerFallSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_FALL_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BG_OUTER;
        }

        if (WELL_ORIGIN_X..WELL_ORIGIN_X + WELL_PIXEL_WIDTH).contains(&x)
            && (WELL_ORIGIN_Y..WELL_ORIGIN_Y + WELL_PIXEL_HEIGHT).contains(&y)
        {
            return self.sample_well(x - WELL_ORIGIN_X, y - WELL_ORIGIN_Y);
        }

        if let Some(c) = sample_well_frame(x, y) {
            return c;
        }

        if (SIDE_X0..SIDE_X1).contains(&x) {
            return self.sample_side_column(x, y);
        }

        BG_OUTER
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_FALL_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let is_de = self.language() == LanguageTag::DE;
        Some(match self.phase() {
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::GameOver => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy("GAME OVER"),
                accent: GAME_OVER_RED,
            }),
            GamePhase::Playing | GamePhase::Clearing { .. } => hud,
        })
    }
}

impl BadgerFallSession {
    fn sample_well(&self, wx: u32, wy: u32) -> Color {
        let col = (wx / TILE_SIZE) as usize;
        let row = (wy / TILE_SIZE) as usize;
        let lx = wx % TILE_SIZE;
        let ly = wy % TILE_SIZE;

        if let GamePhase::Clearing { mask, remaining_ms } = self.phase() {
            if row < WELL_ROWS && (mask & (1u32 << row)) != 0 {
                let bright = (remaining_ms / 45) % 2 == 0;
                return if bright { FLASH_WHITE } else { ACCENT_CYAN };
            }
        }

        if matches!(self.phase(), GamePhase::Playing | GamePhase::Paused) {
            let active = self.active_piece();
            for cell in active.cells() {
                if cell.col() == col as i8 && cell.row() == row as i8 {
                    return active
                        .kind()
                        .palette()
                        .bevel_pixel(lx, ly, TILE_SIZE, WELL_BG);
                }
            }
        }

        if col < WELL_COLS && row < WELL_ROWS {
            if let Cell::Filled(kind) = self.playfield().cell_at(col, row) {
                return kind.palette().bevel_pixel(lx, ly, TILE_SIZE, WELL_BG);
            }
        }

        if matches!(self.phase(), GamePhase::Playing | GamePhase::Paused) {
            let ghost = self.ghost_piece();
            for cell in ghost.cells() {
                if cell.col() == col as i8 && cell.row() == row as i8 {
                    return sample_ghost_tile(ghost.kind().palette(), lx, ly, TILE_SIZE);
                }
            }
        }

        if lx == 0 || ly == 0 {
            WELL_GRID
        } else {
            WELL_BG
        }
    }

    fn sample_side_column(&self, x: u32, y: u32) -> Color {
        if let Some(c) = sample_label(x, y, SIDE_X0 + 2, 12, "NEXT", ACCENT_CYAN) {
            return c;
        }
        if (NEXT_BOX_Y0..NEXT_BOX_Y1).contains(&y) {
            if is_box_border(x, y, SIDE_X0, NEXT_BOX_Y0, SIDE_X1, NEXT_BOX_Y1) {
                return PANEL_BORDER;
            }
            let queue = self.queue();
            if let Some(c) = sample_mini_piece(
                queue[0],
                queue[0].palette(),
                x,
                y,
                SIDE_X0 + 9,
                NEXT_BOX_Y0 + 12,
            ) {
                return c;
            }
            if let Some(c) = sample_mini_piece(
                queue[1],
                queue[1].palette(),
                x,
                y,
                SIDE_X0 + 9,
                NEXT_BOX_Y0 + 62,
            ) {
                return c;
            }
            return PANEL_BG;
        }

        if let Some(c) = sample_label(x, y, SIDE_X0 + 2, 150, "HOLD", LABEL_TEXT) {
            return c;
        }
        if (HOLD_BOX_Y0..HOLD_BOX_Y1).contains(&y) {
            if is_box_border(x, y, SIDE_X0, HOLD_BOX_Y0, SIDE_X1, HOLD_BOX_Y1) {
                return PANEL_BORDER;
            }
            if let Some(held) = self.hold_piece() {
                let pal = if self.is_hold_locked() {
                    DIMMED_PALETTE
                } else {
                    held.palette()
                };
                if let Some(c) = sample_mini_piece(held, pal, x, y, SIDE_X0 + 9, HOLD_BOX_Y0 + 14) {
                    return c;
                }
            }
            return PANEL_BG;
        }

        if (BADGE_BOX_Y0..BADGE_BOX_Y1).contains(&y) {
            if is_box_border(x, y, SIDE_X0, BADGE_BOX_Y0, SIDE_X1, BADGE_BOX_Y1) {
                return PANEL_BORDER;
            }
            if let Some(c) = sample_badger_emblem(x, y, SIDE_X0 + 33, BADGE_BOX_Y0 + 36) {
                return c;
            }
            if let Some(c) =
                sample_label(x, y, SIDE_X0 + 9, BADGE_BOX_Y1 - 14, "BADGER", ACCENT_CYAN)
            {
                return c;
            }
            return PANEL_BG;
        }

        BG_OUTER
    }
}

fn sample_well_frame(x: u32, y: u32) -> Option<Color> {
    let x0 = WELL_ORIGIN_X - 4;
    let y0 = WELL_ORIGIN_Y - 4;
    let x1 = WELL_ORIGIN_X + WELL_PIXEL_WIDTH + 4;
    let y1 = WELL_ORIGIN_Y + WELL_PIXEL_HEIGHT + 4;
    if x < x0 || x >= x1 || y < y0 || y >= y1 {
        return None;
    }
    if x == x0 || y == y0 {
        Some(FRAME_LIGHT)
    } else if x + 1 == x1 || y + 1 == y1 {
        Some(FRAME_DARK)
    } else if x + 1 == WELL_ORIGIN_X
        || x == WELL_ORIGIN_X + WELL_PIXEL_WIDTH
        || y + 1 == WELL_ORIGIN_Y
        || y == WELL_ORIGIN_Y + WELL_PIXEL_HEIGHT
    {
        Some(ACCENT_CYAN)
    } else {
        Some(FRAME_MID)
    }
}

fn sample_ghost_tile(palette: TilePalette, lx: u32, ly: u32, size: u32) -> Color {
    if lx == 1 || ly == 1 || lx + 2 == size || ly + 2 == size {
        palette.base()
    } else if lx == 0 || ly == 0 || lx + 1 == size || ly + 1 == size {
        WELL_BG
    } else {
        palette.shadow().lerp(WELL_BG, 3, 4)
    }
}

fn sample_mini_piece(
    kind: PieceKind,
    palette: TilePalette,
    x: u32,
    y: u32,
    origin_x: u32,
    origin_y: u32,
) -> Option<Color> {
    const MINI: u32 = 12;
    if x < origin_x || y < origin_y {
        return None;
    }
    let rx = x - origin_x;
    let ry = y - origin_y;
    if rx >= MINI * 4 || ry >= MINI * 4 {
        return None;
    }
    let col = (rx / MINI) as i8;
    let row = (ry / MINI) as i8;
    let lx = rx % MINI;
    let ly = ry % MINI;

    for cell in kind.cells(Rotation::R0) {
        if cell.col() == col && cell.row() == row {
            return Some(palette.bevel_pixel(lx, ly, MINI, WELL_BG));
        }
    }
    None
}

fn sample_badger_emblem(x: u32, y: u32, cx: u32, cy: u32) -> Option<Color> {
    let dx = x as i32 - cx as i32;
    let dy = y as i32 - cy as i32;
    let d2 = dx * dx + dy * dy;

    let left_ear = (dx + 11) * (dx + 11) + (dy + 13) * (dy + 13) <= 25;
    let right_ear = (dx - 11) * (dx - 11) + (dy + 13) * (dy + 13) <= 25;
    if left_ear || right_ear {
        let inner_l = (dx + 11) * (dx + 11) + (dy + 13) * (dy + 13) <= 9;
        let inner_r = (dx - 11) * (dx - 11) + (dy + 13) * (dy + 13) <= 9;
        return Some(if inner_l || inner_r {
            Color::rgb(0xE8, 0xEE, 0xF8)
        } else {
            Color::rgb(0x22, 0x28, 0x36)
        });
    }

    if d2 > 16 * 16 {
        return None;
    }

    if dx.abs() <= 2 && (5..=8).contains(&dy) {
        return Some(Color::rgb(0x14, 0x18, 0x22));
    }

    if (dx == -6 || dx == 6) && (-1..=1).contains(&dy) {
        return Some(ACCENT_GOLD);
    }

    if (4..=10).contains(&dx.abs()) && (-9..=5).contains(&dy) {
        return Some(Color::rgb(0x22, 0x28, 0x36));
    }

    Some(Color::rgb(0xEC, 0xF0, 0xF8))
}

fn is_box_border(x: u32, y: u32, x0: u32, y0: u32, x1: u32, y1: u32) -> bool {
    x == x0 || x + 1 == x1 || y == y0 || y + 1 == y1
}

fn sample_label(
    x: u32,
    y: u32,
    origin_x: u32,
    origin_y: u32,
    text: &str,
    color: Color,
) -> Option<Color> {
    if y < origin_y || y >= origin_y + 7 || x < origin_x {
        return None;
    }
    let rx = x - origin_x;
    let char_idx = (rx / 6) as usize;
    let col = rx % 6;
    if col >= 5 {
        return None;
    }
    let &byte = text.as_bytes().get(char_idx)?;
    let row = y - origin_y;
    if UppercaseAsciiGlyphs::new()
        .glyph(byte as char)
        .is_some_and(|glyph| glyph.is_lit(col, row))
    {
        Some(color)
    } else {
        None
    }
}
