//! Zero-allocation procedural [`MediaSurfaceSource`] arcade renderer for [`BadgerMazeSession`].
//!
//! Computes every maze and actor pixel on the fly using power-of-two tile math (`TILE_SIZE = 16`,
//! shift by `4`) with zero framebuffer RAM overhead, and publishes the top arcade HUD and phase
//! overlays declaratively via [`GameHud`] so both Desktop and TV Console render typography
//! natively in display resolution (`R11`).

use badger_compositor::{
    Color, GameHud, HudLeaderboard, HudLeaderboardRow, HudLives, HudMetric, HudNameEntry,
    HudOverlay, HudSidebarBoard, HudText, LifeIcon, MediaSurfaceSource, HUD_LABEL, HUD_VALUE,
    MAX_HUD_LEADERBOARD_ROWS, MAX_HUD_SIDEBAR_ROWS,
};

use crate::engine::{BadgerMazeSession, GamePhase, MAX_LIVES};
use crate::gamepad_sketch::{GamepadSketch, GAMEPAD_SURFACE_ID};
use crate::ghost::{Ghost, GhostMode};
use crate::highscore::HIGH_SCORE_SLOTS;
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
const ACCENT_GOLD: Color = Color::rgb(255, 218, 10);
const BADGER_WHITE: Color = Color::rgb(246, 248, 252);
const BADGER_DARK: Color = Color::rgb(34, 40, 54);
const BADGER_NOSE: Color = Color::rgb(18, 20, 28);
const BADGER_EYE: Color = Color::rgb(255, 224, 96);
const GAME_OVER_COLOR: Color = Color::rgb(255, 68, 68);
const EYE_WHITE: Color = Color::rgb(250, 252, 255);
const EYE_PUPIL: Color = Color::rgb(18, 44, 170);
const CHERRY_RED: Color = Color::rgb(236, 44, 58);
const CHERRY_SHINE: Color = Color::rgb(255, 210, 214);
const CHERRY_STEM: Color = Color::rgb(78, 214, 96);

/// Builds the declarative, resolution-independent [`GameHud`] for `session`.
fn build_game_hud(session: &BadgerMazeSession) -> GameHud {
    let strings = BadgerMazeStrings::for_language(session.language());

    let score_metric = HudMetric::new(
        HudText::from_str_lossy(strings.hud_score()),
        HudText::from_u32_6(session.score()),
        HUD_LABEL,
        HUD_VALUE,
    )
    .with_dim_leading_zeros();

    let mut high_metric = HudMetric::new(
        HudText::from_str_lossy(strings.hud_high_score()),
        HudText::from_u32_6(session.high_score()),
        ACCENT_GOLD,
        ACCENT_GOLD,
    )
    .with_dim_leading_zeros();
    if let Some(top) = session.high_scores().top_entry() {
        if session.high_score() == top.score() {
            high_metric = high_metric.with_suffix(HudText::from_str_lossy(top.name().as_str()));
        }
    }

    let level_metric = HudMetric::new(
        HudText::from_str_lossy(strings.hud_level()),
        HudText::from_u16_2(session.level()),
        HUD_LABEL,
        HUD_VALUE,
    )
    .with_dim_leading_zeros();

    let lives = HudLives::new(
        HudText::from_str_lossy(strings.hud_lives()),
        session.lives().min(MAX_LIVES),
        HUD_LABEL,
        BADGER_WHITE,
    )
    .with_icon(LifeIcon::Badger);

    let hud = GameHud::empty()
        .with_metric(score_metric)
        .with_metric(high_metric)
        .with_metric(level_metric)
        .with_lives(lives)
        .with_sidebar(build_sidebar_board(session, strings));

    match build_phase_overlay(session, strings) {
        Some(overlay) => hud.with_overlay(overlay),
        None => hud,
    }
}

fn build_sidebar_board(session: &BadgerMazeSession, strings: BadgerMazeStrings) -> HudSidebarBoard {
    let ranking = session.live_leaderboard();
    let mut rows = [None; MAX_HUD_SIDEBAR_ROWS];
    for (idx, row) in ranking
        .rows()
        .iter()
        .flatten()
        .take(MAX_HUD_SIDEBAR_ROWS)
        .enumerate()
    {
        rows[idx] = Some(HudLeaderboardRow::new(
            row.rank(),
            HudText::from_str_lossy(row.name().as_str()),
            row.score(),
            row.level(),
            row.is_current_player(),
        ));
    }
    HudSidebarBoard::new(
        HudText::from_str_lossy(strings.hall_title()),
        rows,
        ACCENT_GOLD,
    )
}

fn build_phase_overlay(
    session: &BadgerMazeSession,
    strings: BadgerMazeStrings,
) -> Option<HudOverlay> {
    match session.phase() {
        GamePhase::Paused => Some(HudOverlay::Banner {
            title: HudText::from_str_lossy(strings.overlay_label(GamePhase::Paused)?),
            accent: ACCENT_GOLD,
        }),
        GamePhase::NameEntry => {
            let digits = HudText::from_u32_6(session.score());
            let score_line =
                HudText::from_args(format_args!("{} {}", strings.hud_score(), digits.as_str()));
            let entry = session.name_entry();
            Some(HudOverlay::NameEntry(HudNameEntry::new(
                HudText::from_str_lossy(strings.entry_title()),
                score_line,
                HudText::from_str_lossy(strings.entry_prompt()),
                HudText::from_str_lossy(strings.entry_hint()),
                *entry.chars(),
                entry.cursor() as u8,
                ACCENT_GOLD,
            )))
        }
        GamePhase::GameOver => {
            if session.high_scores().count() == 0 {
                return Some(HudOverlay::Banner {
                    title: HudText::from_str_lossy(strings.overlay_label(GamePhase::GameOver)?),
                    accent: GAME_OVER_COLOR,
                });
            }
            let mut rows = [None; MAX_HUD_LEADERBOARD_ROWS];
            let highlight = session.last_high_score_rank();
            for (idx, slot) in session
                .high_scores()
                .entries()
                .iter()
                .enumerate()
                .take(HIGH_SCORE_SLOTS.min(MAX_HUD_LEADERBOARD_ROWS))
            {
                let Some(entry) = slot else {
                    break;
                };
                rows[idx] = Some(HudLeaderboardRow::new(
                    (idx + 1) as u8,
                    HudText::from_str_lossy(entry.name().as_str()),
                    entry.score(),
                    entry.level(),
                    highlight == Some(idx),
                ));
            }
            Some(HudOverlay::Leaderboard(HudLeaderboard::new(
                HudText::from_str_lossy("GAME OVER"),
                HudText::from_str_lossy(strings.hall_title()),
                HudText::from_str_lossy(strings.restart_hint()),
                rows,
                GAME_OVER_COLOR,
                ACCENT_GOLD,
            )))
        }
        _ => None,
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

        let px = x as i16;
        let py = y as i16;
        self.sample_actor(px, py)
            .unwrap_or_else(|| self.sample_maze(TilePixel::from_surface(x, y)))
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
        let row = (y >> 4) as usize;
        let ly = (y & 15) as u8;
        let tick = self.tick_counter();
        let layout = MazeLayout::new();
        let wall_border =
            if matches!(self.phase(), GamePhase::LevelClear { .. }) && ((tick / 6) & 1) == 0 {
                WALL_BORDER_FLASH
            } else {
                WALL_BORDER
            };
        let has_fruit_row = self.fruit().is_some() && row == FRUIT_TILE.row() as usize;
        let fruit_col = FRUIT_TILE.col() as usize;
        let power_radius_sq = if ((tick / 8) & 1) == 0 { 24i16 } else { 15i16 };

        // 1. Tile-span maze fill: compute wall neighbor flags once per 16-pixel tile instead of
        //    16 times per tile, and fill uniform interior spans directly.
        let mut x = x0;
        while x < x_end {
            let col = x >> 4;
            let lx_start = x & 15;
            let tile_end = ((col + 1) << 4).min(x_end);
            let dst = &mut row_out[x - x0..tile_end - x0];

            match layout.tile_at(col, row) {
                Tile::Wall => {
                    fill_wall_span(layout, col, row, lx_start, ly, wall_border, dst);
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
                    if self.pellets().has_power(col, row) {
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
                    } else if self.pellets().has_dot(col, row) && (6..=9).contains(&ly) {
                        let d0 = 6usize.saturating_sub(lx_start);
                        let d1 = 10usize.saturating_sub(lx_start).min(dst.len());
                        if d0 < d1 {
                            dst[d0..d1].fill(DOT_COLOR);
                        }
                    }
                    if has_fruit_row && col == fruit_col {
                        for (i, slot) in dst.iter_mut().enumerate() {
                            if let Some(c) = sample_cherry((lx_start + i) as u8, ly) {
                                *slot = c;
                            }
                        }
                    }
                }
            }
            x = tile_end;
        }

        // 2. Sparse actor overlay: only test actors whose 15-pixel vertical bounding box overlaps
        //    this scanline (in reverse priority order: player first, then ghosts 3..=0, matching
        //    `sample_actor`'s ghosts 0..4 > player priority).
        let py = y as i16;
        if !matches!(self.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
            let cx = self.player_pos().x();
            let cy = self.player_pos().y();
            if (py - cy).abs() <= 7 {
                let ax0 = (cx - 7).max(x0 as i16) as usize;
                let ax1 = (cx + 8).min(x_end as i16);
                if (ax0 as i16) < ax1 {
                    for px in ax0..(ax1 as usize) {
                        if let Some(c) = sample_player(self, px as i16, py) {
                            row_out[px - x0] = c;
                        }
                    }
                }
            }
        }

        let fright = FrightPalette::for_timer(self.frightened_ticks(), tick);
        for ghost in self.ghosts().iter().rev() {
            let cx = ghost.pos().x();
            let cy = ghost.pos().y();
            if (py - cy).abs() <= 7 {
                let ax0 = (cx - 7).max(x0 as i16) as usize;
                let ax1 = (cx + 8).min(x_end as i16);
                if (ax0 as i16) < ax1 {
                    for px in ax0..(ax1 as usize) {
                        if let Some(c) = sample_bug(*ghost, px as i16, py, tick, fright) {
                            row_out[px - x0] = c;
                        }
                    }
                }
            }
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id == BADGER_MAZE_SURFACE_ID {
            Some(build_game_hud(self))
        } else {
            None
        }
    }
}

impl BadgerMazeSession {
    fn sample_actor(&self, px: i16, py: i16) -> Option<Color> {
        let tick = self.tick_counter();
        let fright = FrightPalette::for_timer(self.frightened_ticks(), tick);

        for ghost in self.ghosts() {
            if let Some(c) = sample_bug(*ghost, px, py, tick, fright) {
                return Some(c);
            }
        }

        if !matches!(self.phase(), GamePhase::NameEntry | GamePhase::GameOver) {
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

fn fill_wall_span(
    layout: MazeLayout,
    col: usize,
    row: usize,
    lx_start: usize,
    ly: u8,
    border_color: Color,
    dst: &mut [Color],
) {
    let c = col as isize;
    let r = row as isize;
    let left_open = layout.is_open(c - 1, r);
    let right_open = layout.is_open(c + 1, r);
    let up_open = layout.is_open(c, r - 1);
    let down_open = layout.is_open(c, r + 1);

    let full_row_border = (up_open && ly <= 2)
        || (down_open && ly >= 13)
        || (row == 0 && ly <= 1)
        || (row + 1 == MAZE_ROWS && ly >= 14);
    if full_row_border {
        dst.fill(border_color);
        return;
    }

    dst.fill(WALL_FILL);

    let left_inner = (!left_open && !up_open && ly <= 2 && layout.is_open(c - 1, r - 1))
        || (!left_open && !down_open && ly >= 13 && layout.is_open(c - 1, r + 1));
    let left_border_w = if left_open || left_inner {
        3usize
    } else if col == 0 {
        2usize
    } else {
        0usize
    };
    if left_border_w > lx_start {
        let count = (left_border_w - lx_start).min(dst.len());
        dst[..count].fill(border_color);
    }

    let right_inner = (!right_open && !up_open && ly <= 2 && layout.is_open(c + 1, r - 1))
        || (!right_open && !down_open && ly >= 13 && layout.is_open(c + 1, r + 1));
    let right_border_start = if right_open || right_inner {
        13usize
    } else if col + 1 == MAZE_COLS {
        14usize
    } else {
        16usize
    };
    if right_border_start < 16 {
        let r0 = right_border_start.saturating_sub(lx_start);
        if r0 < dst.len() {
            dst[r0..].fill(border_color);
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

const SPRITE_SIZE: usize = 15;
const SPRITE_RADIUS: i16 = (SPRITE_SIZE / 2) as i16;
const SPRITE_MAX: usize = SPRITE_SIZE - 1;

/// 15×15 right-facing Pac-Badger Classic (Variant A) sprite frames:
/// `W` = white fur, `D` = dark eye stripe / inner ear, `N` = nose, `E` = golden eye, `.` = transparent.
const PAC_BADGER_CLOSED: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWW.",
    b".WWWWWWDDDDDWN.",
    b".WWWWWWWWWWWNN.",
    b".WWWWWWWWWWWWW.",
    b".WWWWWWWWWWWWW.",
    b"..WWWWWWWWWWW..",
    b"..WWWWWWWWWWW..",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

const PAC_BADGER_HALF: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWW.",
    b".WWWWWWDDDDDWN.",
    b".WWWWWWW.......",
    b".WWWWWW........",
    b".WWWWWWWWW.....",
    b"..WWWWWWWWWW...",
    b"..WWWWWWWWWWW..",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

const PAC_BADGER_OPEN: [&[u8; SPRITE_SIZE]; SPRITE_SIZE] = [
    b"...WWW.........",
    b"..WDDWWWWW.....",
    b"..WWDDDDWWWW...",
    b"..WWDDDDDDWWW..",
    b".WWWDDDDEEDWWW.",
    b".WWWDDDDDDWWWN.",
    b".WWWWWWDD......",
    b".WWWWW.........",
    b".WWWWW.........",
    b".WWWWWW........",
    b"..WWWWWWW......",
    b"..WWWWWWWWWW...",
    b"...WWWWWWWWW...",
    b".....WWWWW.....",
    b"...............",
];

/// Immutable side-profile Pac-Badger sprite value object.
#[derive(Clone, Copy)]
struct BadgerSprite {
    phase: GamePhase,
    tick: u32,
    dir: Direction,
}

impl BadgerSprite {
    const fn new(phase: GamePhase, tick: u32, dir: Direction) -> Self {
        Self { phase, tick, dir }
    }

    fn sample(self, dx: i16, dy: i16) -> Option<Color> {
        if dx.abs() > SPRITE_RADIUS || dy.abs() > SPRITE_RADIUS {
            return None;
        }
        let x = (dx + SPRITE_RADIUS) as usize;
        let y = (dy + SPRITE_RADIUS) as usize;
        let (sx, sy) = match self.dir {
            Direction::Right => (x, y),
            Direction::Left => (SPRITE_MAX - x, y),
            Direction::Up => (SPRITE_MAX - y, x),
            Direction::Down => (y, SPRITE_MAX - x),
        };
        let grid = match self.phase {
            GamePhase::Ready { .. } | GamePhase::LevelClear { .. } | GamePhase::GameOver => {
                &PAC_BADGER_CLOSED
            }
            _ => match (self.tick / 3) & 3 {
                0 => &PAC_BADGER_CLOSED,
                1 | 3 => &PAC_BADGER_HALF,
                _ => &PAC_BADGER_OPEN,
            },
        };
        match grid[sy][sx] {
            b'W' => Some(BADGER_WHITE),
            b'D' => Some(BADGER_DARK),
            b'N' => Some(BADGER_NOSE),
            b'E' => Some(BADGER_EYE),
            _ => None,
        }
    }
}

fn sample_player(session: &BadgerMazeSession, px: i16, py: i16) -> Option<Color> {
    let dx = px - session.player_pos().x();
    let dy = py - session.player_pos().y();
    if let GamePhase::Dying { ticks_left } = session.phase() {
        if dx.abs() > SPRITE_RADIUS || dy.abs() > SPRITE_RADIUS {
            return None;
        }
        let dist_sq = i32::from(dx) * i32::from(dx) + i32::from(dy) * i32::from(dy);
        return (dist_sq <= i32::from(ticks_left.min(44))).then_some(BADGER_WHITE);
    }
    BadgerSprite::new(
        session.phase(),
        session.tick_counter(),
        session.player_dir(),
    )
    .sample(dx, dy)
}

fn sample_bug(ghost: Ghost, px: i16, py: i16, tick: u32, fright: FrightPalette) -> Option<Color> {
    let dx = px - ghost.pos().x();
    let dy = py - ghost.pos().y();
    if dx.abs() > 7 || dy.abs() > 7 {
        return None;
    }

    let mode = ghost.mode();
    if mode == GhostMode::Eyes {
        return sample_bug_eyes(dx, dy, ghost.dir());
    }

    let adx = dx.abs();
    let stride = ((tick / 4) & 1) as i16;
    let is_fright = mode == GhostMode::Frightened;
    let base_color = if is_fright {
        fright.body
    } else {
        ghost.kind().color()
    };
    let trim = base_color.lerp(BG_COLOR, 1, 2);
    let highlight = base_color.lerp(EYE_WHITE, 1, 3);

    // Antennae above the bug's head (tucked when frightened).
    if !is_fright {
        if (dy == -5 && adx == 2) || (dy == -6 && adx == 3) {
            return Some(trim);
        }
        if dy == -7 && adx == 4 {
            return Some(highlight);
        }
    } else if dy == -5 && adx == 2 {
        return Some(fright.face);
    }

    // Six animated scuttling legs (3 per side).
    if adx == 6 || adx == 7 {
        let (front_y, mid_y, back_y) = (-1 + stride, 2 - stride, 5 - stride);
        let on_leg = (adx == 6 && (dy == front_y || dy == mid_y || dy == back_y))
            || (adx == 7 && (dy == front_y - 1 || dy == mid_y || dy == back_y + 1));
        if on_leg {
            return Some(if is_fright { fright.face } else { trim });
        }
    }

    // Rounded oval bug shell (`dx in -5..=5`, `dy in -4..=6`).
    let cy = dy - 1;
    let in_shell = adx <= 5
        && (-4..=6).contains(&dy)
        && ((dx as i32) * (dx as i32) * 6 + (cy as i32) * (cy as i32) * 5 <= 158);
    if !in_shell {
        return None;
    }

    if is_fright {
        if (dy == -2 || dy == -1) && (dx == -3 || dx == -2 || dx == 2 || dx == 3) {
            return Some(fright.face);
        }
        let zig = if ((dx + 4) & 1) == 0 { 2 } else { 3 };
        if dy == zig && (-3..=3).contains(&dx) {
            return Some(fright.face);
        }
        return Some(fright.body);
    }

    if let Some(eye) = sample_bug_eyes(dx, dy, ghost.dir()) {
        return Some(eye);
    }
    if (dy == 0 && adx <= 4) || (dx == 0 && (0..=5).contains(&dy)) {
        return Some(trim);
    }
    if (dx == -3 || dx == 2) && dy == 2 {
        return Some(highlight);
    }
    Some(base_color)
}

fn sample_bug_eyes(dx: i16, dy: i16, dir: Direction) -> Option<Color> {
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

    #[test]
    fn pac_badger_chomp_cycle_and_mouth_orientation() {
        // Ready and GameOver stay closed regardless of tick.
        let ready = BadgerSprite::new(GamePhase::Ready { ticks_left: 20 }, 6, Direction::Right);
        assert_eq!(ready.sample(5, 0), Some(BADGER_NOSE));
        let over = BadgerSprite::new(GamePhase::GameOver, 6, Direction::Right);
        assert_eq!(over.sample(5, 0), Some(BADGER_NOSE));

        // Playing cycles Closed (0) -> Half (3) -> Open (6) -> Half (9).
        let closed = BadgerSprite::new(GamePhase::Playing, 0, Direction::Right);
        let half = BadgerSprite::new(GamePhase::Playing, 3, Direction::Right);
        let open = BadgerSprite::new(GamePhase::Playing, 6, Direction::Right);
        let closing = BadgerSprite::new(GamePhase::Playing, 9, Direction::Right);
        assert_eq!(closed.sample(5, 0), Some(BADGER_NOSE));
        assert_eq!(half.sample(5, 0), None);
        assert_eq!(open.sample(5, 0), None);
        assert_eq!(open.sample(0, 0), None);
        assert_eq!(half.sample(0, 0), Some(BADGER_WHITE));
        assert_eq!(closing.sample(0, 0), Some(BADGER_WHITE));
        assert_eq!(open.sample(-4, 0), Some(BADGER_WHITE));

        // Closed snout and open mouth rotate cleanly across all 4 cardinal directions.
        for (dir, snout, back) in [
            (Direction::Right, (5, 0), (-4, 0)),
            (Direction::Left, (-5, 0), (4, 0)),
            (Direction::Up, (0, -5), (0, 4)),
            (Direction::Down, (0, 5), (0, -4)),
        ] {
            let spr_closed = BadgerSprite::new(GamePhase::Playing, 0, dir);
            let spr_open = BadgerSprite::new(GamePhase::Playing, 6, dir);
            assert_eq!(spr_closed.sample(snout.0, snout.1), Some(BADGER_NOSE));
            assert_eq!(spr_open.sample(snout.0, snout.1), None);
            assert_eq!(spr_open.sample(back.0, back.1), Some(BADGER_WHITE));
        }

        // Out-of-bounds offsets return None without panicking.
        assert_eq!(open.sample(8, 0), None);
        assert_eq!(open.sample(0, -8), None);
    }
}
