//! Zero-allocation procedural [`MediaSurfaceSource`] arcade renderer for [`BadgerMazeSession`].
//!
//! Computes every pixel on the fly using power-of-two tile math (`TILE_SIZE = 16`, shift by `4`)
//! with zero framebuffer RAM overhead.

use badger_compositor::{Color, GlyphMap, MediaSurfaceSource, UppercaseAsciiGlyphs};

use crate::engine::{BadgerMazeSession, GamePhase};
use crate::gamepad_sketch::{GamepadSketch, GAMEPAD_SURFACE_ID};
use crate::ghost::{Ghost, GhostMode};
use crate::maze::{
    Direction, MazeLayout, Tile, FRUIT_TILE, MAZE_COLS, MAZE_ROWS, SURFACE_HEIGHT, SURFACE_WIDTH,
};
use crate::ui::BadgerMazeStrings;

/// Stable ADR-001 [`badger_compositor::UiNode::MediaSurface`] identifier for Badger Maze (`"PACM"`).
pub const BADGER_MAZE_SURFACE_ID: u32 = 0x5041_434D;

const BG_COLOR: Color = Color::rgb(8, 10, 22);
const WALL_BORDER: Color = Color::rgb(42, 104, 255);
const WALL_BORDER_FLASH: Color = Color::rgb(228, 240, 255);
const WALL_FILL: Color = Color::rgb(13, 24, 70);
const GATE_COLOR: Color = Color::rgb(255, 168, 214);
const DOT_COLOR: Color = Color::rgb(255, 224, 178);
const POWER_COLOR: Color = Color::rgb(255, 244, 196);
const PLAYER_COLOR: Color = Color::rgb(255, 218, 10);
const GAME_OVER_COLOR: Color = Color::rgb(255, 68, 68);
const OVERLAY_BG: Color = Color::rgb(10, 14, 34);
const EYE_WHITE: Color = Color::rgb(250, 252, 255);
const EYE_PUPIL: Color = Color::rgb(18, 44, 170);
const CHERRY_RED: Color = Color::rgb(236, 44, 58);
const CHERRY_SHINE: Color = Color::rgb(255, 210, 214);
const CHERRY_STEM: Color = Color::rgb(78, 214, 96);

/// Centered arcade overlay banner painted directly over the dimmed maze for `Paused` and
/// `GameOver` phases (immutable, zero-heap, scaled cleanly with the `MediaSurface`).
#[derive(Clone, Copy)]
struct PhaseOverlay {
    label: &'static str,
    accent: Color,
}

impl PhaseOverlay {
    const GLYPH_SCALE: u32 = 3;
    const GLYPH_W: u32 = 5 * Self::GLYPH_SCALE;
    const GLYPH_H: u32 = 7 * Self::GLYPH_SCALE;
    const GLYPH_STEP: u32 = 6 * Self::GLYPH_SCALE;
    const BORDER: u32 = 2;
    const PAD_X: u32 = 16;
    const PAD_Y: u32 = 12;

    const fn new(label: &'static str, accent: Color) -> Self {
        Self { label, accent }
    }

    fn for_session(session: &BadgerMazeSession) -> Option<Self> {
        let phase = session.phase();
        let label = BadgerMazeStrings::for_language(session.language()).overlay_label(phase)?;
        let accent = match phase {
            GamePhase::GameOver => GAME_OVER_COLOR,
            _ => PLAYER_COLOR,
        };
        Some(Self::new(label, accent))
    }

    fn sample(self, x: u32, y: u32) -> Option<Color> {
        let chars = self.label.len() as u32;
        if chars == 0 {
            return None;
        }
        let text_w = chars
            .saturating_mul(Self::GLYPH_STEP)
            .saturating_sub(Self::GLYPH_SCALE);
        let box_w = text_w.saturating_add(Self::PAD_X * 2);
        let box_h = Self::GLYPH_H.saturating_add(Self::PAD_Y * 2);
        let box_x = u32::from(SURFACE_WIDTH).saturating_sub(box_w) / 2;
        let box_y = u32::from(SURFACE_HEIGHT).saturating_sub(box_h) / 2;

        if x < box_x || x >= box_x + box_w || y < box_y || y >= box_y + box_h {
            return None;
        }

        let lx = x - box_x;
        let ly = y - box_y;
        if lx < Self::BORDER
            || lx >= box_w - Self::BORDER
            || ly < Self::BORDER
            || ly >= box_h - Self::BORDER
        {
            return Some(self.accent);
        }

        if (Self::PAD_X..Self::PAD_X + text_w).contains(&lx)
            && (Self::PAD_Y..Self::PAD_Y + Self::GLYPH_H).contains(&ly)
        {
            let tx = lx - Self::PAD_X;
            let ty = ly - Self::PAD_Y;
            let char_idx = (tx / Self::GLYPH_STEP) as usize;
            let in_char_x = tx % Self::GLYPH_STEP;
            if in_char_x < Self::GLYPH_W {
                if let Some(&byte) = self.label.as_bytes().get(char_idx) {
                    let col = in_char_x / Self::GLYPH_SCALE;
                    let row = ty / Self::GLYPH_SCALE;
                    if UppercaseAsciiGlyphs::new()
                        .glyph(byte as char)
                        .is_some_and(|glyph| glyph.is_lit(col, row))
                    {
                        return Some(self.accent);
                    }
                }
            }
        }

        Some(OVERLAY_BG)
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

/// Typed color pair for frightened ghosts (replaces naked `flash_fright: bool`).
#[derive(Clone, Copy)]
struct FrightPalette {
    body: Color,
    face: Color,
}

impl FrightPalette {
    const BLUE: Self = Self {
        body: Color::rgb(34, 68, 255),
        face: Color::rgb(255, 224, 200),
    };
    const FLASH: Self = Self {
        body: Color::rgb(240, 244, 255),
        face: Color::rgb(230, 56, 56),
    };

    const fn for_timer(frightened_ticks: u16, tick: u32) -> Self {
        if frightened_ticks == 0 || frightened_ticks > 80 {
            Self::BLUE
        } else if ((tick / 6) & 1) == 0 {
            Self::FLASH
        } else {
            Self::BLUE
        }
    }
}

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

        let overlay = PhaseOverlay::for_session(self);
        if let Some(banner) = overlay {
            if let Some(pixel) = banner.sample(x, y) {
                return pixel;
            }
        }

        let px = x as i16;
        let py = y as i16;
        let color = self
            .sample_actor(px, py)
            .unwrap_or_else(|| self.sample_maze(TilePixel::from_surface(x, y)));

        if overlay.is_some() {
            dim_color(color)
        } else {
            color
        }
    }
}

impl BadgerMazeSession {
    fn sample_actor(&self, px: i16, py: i16) -> Option<Color> {
        let tick = self.tick_counter();
        let fright = FrightPalette::for_timer(self.frightened_ticks(), tick);

        for ghost in self.ghosts() {
            if let Some(c) = sample_ghost(*ghost, px, py, tick, fright) {
                return Some(c);
            }
        }

        if self.phase() != GamePhase::GameOver {
            if let Some(c) = sample_player(self, px, py) {
                return Some(c);
            }
        }

        None
    }

    fn sample_maze(&self, tp: TilePixel) -> Color {
        let layout = MazeLayout::new();
        match layout.tile_at(tp.col, tp.row) {
            Tile::Wall => {
                let border = if matches!(self.phase(), GamePhase::LevelClear { .. })
                    && ((self.tick_counter() / 6) & 1) == 0
                {
                    WALL_BORDER_FLASH
                } else {
                    WALL_BORDER
                };
                sample_wall(layout, tp, border)
            }
            Tile::GhostGate => {
                if (6..=9).contains(&tp.ly) {
                    GATE_COLOR
                } else {
                    BG_COLOR
                }
            }
            _ => {
                if self.fruit().is_some()
                    && tp.col == FRUIT_TILE.col() as usize
                    && tp.row == FRUIT_TILE.row() as usize
                {
                    if let Some(c) = sample_cherry(tp.lx, tp.ly) {
                        return c;
                    }
                }
                if self.pellets().has_power(tp.col, tp.row) {
                    let dx = (tp.lx as i16) - 8;
                    let dy = (tp.ly as i16) - 8;
                    let radius_sq = if ((self.tick_counter() / 8) & 1) == 0 {
                        24
                    } else {
                        15
                    };
                    if dx * dx + dy * dy <= radius_sq {
                        return POWER_COLOR;
                    }
                } else if self.pellets().has_dot(tp.col, tp.row)
                    && (6..=9).contains(&tp.lx)
                    && (6..=9).contains(&tp.ly)
                {
                    return DOT_COLOR;
                }
                BG_COLOR
            }
        }
    }
}

fn sample_wall(layout: MazeLayout, tp: TilePixel, border_color: Color) -> Color {
    let c = tp.col as isize;
    let r = tp.row as isize;
    let left_open = layout.is_open(c - 1, r);
    let right_open = layout.is_open(c + 1, r);
    let up_open = layout.is_open(c, r - 1);
    let down_open = layout.is_open(c, r + 1);

    let on_border = (left_open && tp.lx <= 2)
        || (right_open && tp.lx >= 13)
        || (up_open && tp.ly <= 2)
        || (down_open && tp.ly >= 13);

    let outer_rim = (tp.col == 0 && tp.lx <= 1)
        || (tp.col + 1 == MAZE_COLS && tp.lx >= 14)
        || (tp.row == 0 && tp.ly <= 1)
        || (tp.row + 1 == MAZE_ROWS && tp.ly >= 14);

    let inner_corner = (!left_open
        && !up_open
        && layout.is_open(c - 1, r - 1)
        && tp.lx <= 2
        && tp.ly <= 2)
        || (!right_open && !up_open && layout.is_open(c + 1, r - 1) && tp.lx >= 13 && tp.ly <= 2)
        || (!left_open && !down_open && layout.is_open(c - 1, r + 1) && tp.lx <= 2 && tp.ly >= 13)
        || (!right_open
            && !down_open
            && layout.is_open(c + 1, r + 1)
            && tp.lx >= 13
            && tp.ly >= 13);

    if on_border || outer_rim || inner_corner {
        border_color
    } else {
        WALL_FILL
    }
}

fn sample_player(session: &BadgerMazeSession, px: i16, py: i16) -> Option<Color> {
    let dx = px - session.player_pos().x();
    let dy = py - session.player_pos().y();
    if dx.abs() > 7 || dy.abs() > 7 {
        return None;
    }

    let dist_sq = (dx as i32) * (dx as i32) + (dy as i32) * (dy as i32);

    if let GamePhase::Dying { ticks_left } = session.phase() {
        return (dist_sq <= i32::from(ticks_left.min(44))).then_some(PLAYER_COLOR);
    }
    if dist_sq > 45 {
        return None;
    }

    let (forward, perp) = match session.player_dir() {
        Direction::Right => (dx, dy),
        Direction::Left => (-dx, dy),
        Direction::Up => (-dy, dx),
        Direction::Down => (dy, dx),
    };

    let cycle = ((session.tick_counter() / 3) % 6) as i16;
    let mouth = if cycle <= 3 { cycle } else { 6 - cycle };
    if forward > 0 && perp.abs() * 3 < forward * mouth {
        return None;
    }

    Some(PLAYER_COLOR)
}

fn sample_ghost(ghost: Ghost, px: i16, py: i16, tick: u32, fright: FrightPalette) -> Option<Color> {
    let dx = px - ghost.pos().x();
    let dy = py - ghost.pos().y();
    if dx.abs() > 7 || dy.abs() > 7 {
        return None;
    }

    let mode = ghost.mode();
    if mode == GhostMode::Eyes {
        return sample_ghost_eyes(dx, dy, ghost.dir());
    }

    let in_body = if dy <= 0 {
        (dx as i32) * (dx as i32) + (dy as i32) * (dy as i32) <= 44
    } else if dy <= 4 {
        dx.abs() <= 6
    } else if dy <= 6 && dx.abs() <= 6 {
        let phase = ((tick / 6) & 1) as i16;
        let wave = (dx + 6 + phase) & 3;
        !(dy == 6 && wave == 2)
    } else {
        false
    };
    if !in_body {
        return None;
    }

    if mode == GhostMode::Frightened {
        if (dy == -2 || dy == -1) && (dx == -3 || dx == -2 || dx == 2 || dx == 3) {
            return Some(fright.face);
        }
        let zig = if ((dx + 4) & 1) == 0 { 2 } else { 3 };
        if dy == zig && (-4..=4).contains(&dx) {
            return Some(fright.face);
        }
        return Some(fright.body);
    }

    sample_ghost_eyes(dx, dy, ghost.dir()).or_else(|| Some(ghost.kind().color()))
}

fn sample_ghost_eyes(dx: i16, dy: i16, dir: Direction) -> Option<Color> {
    let look_x = dir.dx();
    let look_y = dir.dy();

    for eye_cx in [-3i16, 3i16] {
        let ex = dx - eye_cx;
        let ey = dy + 2;
        if ex.abs() <= 2 && ey.abs() <= 2 && (ex.abs() + ey.abs() <= 3) {
            let px = ex - look_x;
            let py = ey - look_y;
            if px.abs() <= 1 && py.abs() <= 1 && (px == 0 || py == 0) {
                return Some(EYE_PUPIL);
            }
            return Some(EYE_WHITE);
        }
    }
    None
}

fn sample_cherry(lx: u8, ly: u8) -> Option<Color> {
    let d1 = (i16::from(lx) - 5).pow(2) + (i16::from(ly) - 11).pow(2);
    let d2 = (i16::from(lx) - 11).pow(2) + (i16::from(ly) - 12).pow(2);
    if (lx == 4 && ly == 10) || (lx == 10 && ly == 11) {
        return Some(CHERRY_SHINE);
    }
    if d1 <= 9 || d2 <= 9 {
        return Some(CHERRY_RED);
    }
    if (ly == 3 && (7..=9).contains(&lx))
        || (ly == 4 && (lx == 7 || lx == 9))
        || (ly == 5 && (lx == 6 || lx == 9))
        || (ly == 6 && (lx == 6 || lx == 10))
        || (ly == 7 && (lx == 5 || lx == 10))
        || (ly == 8 && (lx == 5 || lx == 11))
    {
        return Some(CHERRY_STEM);
    }
    None
}

const fn dim_color(c: Color) -> Color {
    Color::rgb(c.red() >> 1, c.green() >> 1, c.blue() >> 1)
}
