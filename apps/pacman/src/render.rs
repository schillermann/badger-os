//! Zero-allocation procedural [`MediaSurfaceSource`] arcade renderer for [`PacmanSession`].
//!
//! Computes every pixel on the fly using power-of-two tile math (`TILE_SIZE = 16`, shift by `4`)
//! with zero framebuffer RAM overhead.

use badger_compositor::{Color, MediaSurfaceSource};

use crate::engine::{GamePhase, PacmanSession};
use crate::ghost::{Ghost, GhostMode};
use crate::maze::{
    Direction, MazeLayout, Tile, FRUIT_TILE, MAZE_COLS, MAZE_ROWS, SURFACE_HEIGHT, SURFACE_WIDTH,
};

/// Stable ADR-001 [`badger_compositor::UiNode::MediaSurface`] identifier for Pac-Man (`"PACM"`).
pub const PACMAN_SURFACE_ID: u32 = 0x5041_434D;

const BG_COLOR: Color = Color::rgb(8, 10, 22);
const WALL_BORDER: Color = Color::rgb(42, 104, 255);
const WALL_BORDER_FLASH: Color = Color::rgb(228, 240, 255);
const WALL_FILL: Color = Color::rgb(13, 24, 70);
const GATE_COLOR: Color = Color::rgb(255, 168, 214);
const DOT_COLOR: Color = Color::rgb(255, 224, 178);
const POWER_COLOR: Color = Color::rgb(255, 244, 196);
const PACMAN_COLOR: Color = Color::rgb(255, 218, 10);
const EYE_WHITE: Color = Color::rgb(250, 252, 255);
const EYE_PUPIL: Color = Color::rgb(18, 44, 170);
const CHERRY_RED: Color = Color::rgb(236, 44, 58);
const CHERRY_SHINE: Color = Color::rgb(255, 210, 214);
const CHERRY_STEM: Color = Color::rgb(78, 214, 96);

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
        if frightened_ticks > 0 && frightened_ticks <= 80 && ((tick / 6) & 1) == 0 {
            Self::FLASH
        } else {
            Self::BLUE
        }
    }
}

impl MediaSurfaceSource for PacmanSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != PACMAN_SURFACE_ID
            || x >= u32::from(SURFACE_WIDTH)
            || y >= u32::from(SURFACE_HEIGHT)
        {
            return BG_COLOR;
        }

        let px = x as i16;
        let py = y as i16;
        let color = self
            .sample_actor(px, py)
            .unwrap_or_else(|| self.sample_maze(TilePixel::from_surface(x, y)));

        if matches!(self.phase(), GamePhase::Paused | GamePhase::GameOver) {
            dim_color(color)
        } else {
            color
        }
    }
}

impl PacmanSession {
    fn sample_actor(&self, px: i16, py: i16) -> Option<Color> {
        let tick = self.tick_counter();
        let fright = FrightPalette::for_timer(self.frightened_ticks(), tick);

        for ghost in self.ghosts() {
            if let Some(c) = sample_ghost(*ghost, px, py, tick, fright) {
                return Some(c);
            }
        }

        if self.phase() != GamePhase::GameOver {
            if let Some(c) = sample_pacman(self, px, py) {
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

fn sample_pacman(session: &PacmanSession, px: i16, py: i16) -> Option<Color> {
    let dx = px - session.pacman_pos().x();
    let dy = py - session.pacman_pos().y();
    if dx.abs() > 7 || dy.abs() > 7 {
        return None;
    }

    let dist_sq = (dx as i32) * (dx as i32) + (dy as i32) * (dy as i32);

    if let GamePhase::Dying { ticks_left } = session.phase() {
        return (dist_sq <= i32::from(ticks_left.min(44))).then_some(PACMAN_COLOR);
    }
    if dist_sq > 45 {
        return None;
    }

    let (forward, perp) = match session.pacman_dir() {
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

    Some(PACMAN_COLOR)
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
        let wave = (dx + 6 + phase).rem_euclid(4);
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
        let zig = if (dx + 4).rem_euclid(2) == 0 { 2 } else { 3 };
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
