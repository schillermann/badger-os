//! Zero-allocation procedural [`MediaSurfaceSource`] arcade renderer for [`BadgerMazeSession`].
//!
//! Computes every pixel on the fly using power-of-two tile math (`TILE_SIZE = 16`, shift by `4`)
//! with zero framebuffer RAM overhead.

use badger_compositor::{Color, GlyphMap, MediaSurfaceSource, UppercaseAsciiGlyphs};

use crate::engine::{BadgerMazeSession, GamePhase, MAX_LIVES};
use crate::gamepad_sketch::{GamepadSketch, GAMEPAD_SURFACE_ID};
use crate::ghost::{Ghost, GhostMode};
use crate::highscore::{HIGH_SCORE_SLOTS, MAX_PLAYER_NAME_LEN};
use crate::maze::{
    Direction, MazeLayout, Tile, FRUIT_TILE, HUD_HEIGHT, MAZE_COLS, MAZE_HEIGHT, MAZE_ROWS,
    SURFACE_HEIGHT, SURFACE_WIDTH,
};
use crate::ui::BadgerMazeStrings;

/// Stable ADR-001 [`badger_compositor::UiNode::MediaSurface`] identifier for Badger Maze (`"PACM"`).
pub const BADGER_MAZE_SURFACE_ID: u32 = 0x5041_434D;

const BG_COLOR: Color = Color::rgb(8, 10, 22);
const HUD_BG: Color = Color::rgb(6, 8, 18);
const HUD_BORDER: Color = Color::rgb(34, 72, 168);
const HUD_LABEL: Color = Color::rgb(148, 168, 206);
const HUD_VALUE: Color = Color::rgb(248, 250, 255);
const WALL_BORDER: Color = Color::rgb(42, 104, 255);
const WALL_BORDER_FLASH: Color = Color::rgb(228, 240, 255);
const WALL_FILL: Color = Color::rgb(13, 24, 70);
const GATE_COLOR: Color = Color::rgb(255, 168, 214);
const DOT_COLOR: Color = Color::rgb(255, 224, 178);
const POWER_COLOR: Color = Color::rgb(255, 244, 196);
const PLAYER_COLOR: Color = Color::rgb(255, 218, 10);
const GAME_OVER_COLOR: Color = Color::rgb(255, 68, 68);
const OVERLAY_BG: Color = Color::rgb(10, 14, 34);
const SLOT_BG_IDLE: Color = Color::rgb(14, 18, 40);
const SLOT_BG_ACTIVE: Color = Color::rgb(24, 34, 72);
const SLOT_BORDER_IDLE: Color = Color::rgb(52, 76, 128);
const OVERLAY_DIVIDER: Color = Color::rgb(42, 64, 118);
const EYE_WHITE: Color = Color::rgb(250, 252, 255);
const EYE_PUPIL: Color = Color::rgb(18, 44, 170);
const CHERRY_RED: Color = Color::rgb(236, 44, 58);
const CHERRY_SHINE: Color = Color::rgb(255, 210, 214);
const CHERRY_STEM: Color = Color::rgb(78, 214, 96);

/// Formats a `u32` as 6 zero-padded ASCII digits (`000000`..`999999`).
const fn format_u32_6(val: u32) -> [u8; 6] {
    let v = if val > 999_999 { 999_999 } else { val };
    [
        b'0' + ((v / 100_000) % 10) as u8,
        b'0' + ((v / 10_000) % 10) as u8,
        b'0' + ((v / 1_000) % 10) as u8,
        b'0' + ((v / 100) % 10) as u8,
        b'0' + ((v / 10) % 10) as u8,
        b'0' + (v % 10) as u8,
    ]
}

/// Formats a `u16` level as 2 zero-padded ASCII digits (`01`..`99`).
const fn format_u16_2(val: u16) -> [u8; 2] {
    let v = if val > 99 { 99 } else { val };
    [b'0' + ((v / 10) % 10) as u8, b'0' + (v % 10) as u8]
}

/// Samples a `scale`-scaled 5×7 uppercase ASCII string at `(x, y)` anchored at `(x0, y0)`.
fn sample_text(text: &[u8], x0: u32, y0: u32, scale: u32, x: u32, y: u32) -> bool {
    if text.is_empty() || x < x0 || y < y0 {
        return false;
    }
    let glyph_w = 5 * scale;
    let glyph_h = 7 * scale;
    let step = 6 * scale;
    let ty = y - y0;
    if ty >= glyph_h {
        return false;
    }
    let tx = x - x0;
    let char_idx = (tx / step) as usize;
    let Some(&byte) = text.get(char_idx) else {
        return false;
    };
    let in_x = tx % step;
    if in_x >= glyph_w {
        return false;
    }
    let col = in_x / scale;
    let row = ty / scale;
    UppercaseAsciiGlyphs::new()
        .glyph(byte as char)
        .is_some_and(|glyph| glyph.is_lit(col, row))
}

const fn text_pixel_width(len: usize, scale: u32) -> u32 {
    if len == 0 {
        return 0;
    }
    (len as u32).saturating_mul(6 * scale).saturating_sub(scale)
}

/// Samples the classic arcade top HUD strip (`0..304` × `0..24`).
fn sample_hud(session: &BadgerMazeSession, x: u32, y: u32) -> Color {
    if y == u32::from(HUD_HEIGHT) - 1 {
        return HUD_BORDER;
    }
    let strings = BadgerMazeStrings::for_language(session.language());

    // Row 1: Labels (`y = 3..10`).
    if (3..10).contains(&y) {
        if sample_text(strings.hud_score().as_bytes(), 6, 3, 1, x, y)
            || sample_text(strings.hud_level().as_bytes(), 192, 3, 1, x, y)
            || sample_text(strings.hud_lives().as_bytes(), 230, 3, 1, x, y)
        {
            return HUD_LABEL;
        }
        if sample_text(strings.hud_high_score().as_bytes(), 82, 3, 1, x, y) {
            return PLAYER_COLOR;
        }
        return HUD_BG;
    }

    // Row 2: Live numeric values + mini Pac-Man life icons (`y = 13..20`).
    if (13..20).contains(&y) {
        let score_digits = format_u32_6(session.score());
        if sample_text(&score_digits, 6, 13, 1, x, y) {
            return HUD_VALUE;
        }

        let best_digits = format_u32_6(session.high_score());
        if sample_text(&best_digits, 82, 13, 1, x, y) {
            return PLAYER_COLOR;
        }
        if let Some(top) = session.high_scores().top_entry() {
            if session.high_score() == top.score()
                && sample_text(top.name().as_str().as_bytes(), 122, 13, 1, x, y)
            {
                return PLAYER_COLOR;
            }
        }

        let level_digits = format_u16_2(session.level());
        if sample_text(&level_digits, 192, 13, 1, x, y) {
            return HUD_VALUE;
        }

        // Mini 7×7 Pac-Man life icons (`x = 230..285`, up to 5 lives).
        let lives = usize::from(session.lives().min(MAX_LIVES));
        for i in 0..lives {
            let cx = 233 + (i as i32) * 11;
            let cy = 16i32;
            let dx = (x as i32) - cx;
            let dy = (y as i32) - cy;
            if dx * dx + dy * dy <= 10 && !(dx > 0 && dy.abs() * 2 < dx) {
                return PLAYER_COLOR;
            }
        }
    }

    HUD_BG
}

/// Centered arcade overlay painted directly over the dimmed maze for `Paused`, `NameEntry`, and
/// `GameOver` phases (zero-heap, scaled cleanly with the `MediaSurface`).
fn sample_phase_overlay(session: &BadgerMazeSession, x: u32, my: u32) -> Option<Color> {
    match session.phase() {
        GamePhase::Paused => sample_simple_banner(
            BadgerMazeStrings::for_language(session.language()).overlay_label(GamePhase::Paused)?,
            PLAYER_COLOR,
            x,
            my,
        ),
        GamePhase::NameEntry => sample_name_entry_overlay(session, x, my),
        GamePhase::GameOver => {
            if session.high_scores().count() == 0 {
                sample_simple_banner(
                    BadgerMazeStrings::for_language(session.language())
                        .overlay_label(GamePhase::GameOver)?,
                    GAME_OVER_COLOR,
                    x,
                    my,
                )
            } else {
                sample_game_over_hall_overlay(session, x, my)
            }
        }
        _ => None,
    }
}

fn has_phase_overlay(phase: GamePhase) -> bool {
    matches!(
        phase,
        GamePhase::Paused | GamePhase::NameEntry | GamePhase::GameOver
    )
}

fn sample_simple_banner(label: &'static str, accent: Color, x: u32, my: u32) -> Option<Color> {
    const GLYPH_SCALE: u32 = 3;
    const GLYPH_H: u32 = 7 * GLYPH_SCALE;
    const BORDER: u32 = 2;
    const PAD_X: u32 = 16;
    const PAD_Y: u32 = 12;

    if label.is_empty() {
        return None;
    }
    let text_w = text_pixel_width(label.len(), GLYPH_SCALE);
    let box_w = text_w.saturating_add(PAD_X * 2);
    let box_h = GLYPH_H.saturating_add(PAD_Y * 2);
    let box_x = u32::from(SURFACE_WIDTH).saturating_sub(box_w) / 2;
    let box_y = u32::from(MAZE_HEIGHT).saturating_sub(box_h) / 2;

    if x < box_x || x >= box_x + box_w || my < box_y || my >= box_y + box_h {
        return None;
    }
    let lx = x - box_x;
    let ly = my - box_y;
    if lx < BORDER || lx >= box_w - BORDER || ly < BORDER || ly >= box_h - BORDER {
        return Some(accent);
    }
    if sample_text(label.as_bytes(), PAD_X, PAD_Y, GLYPH_SCALE, lx, ly) {
        return Some(accent);
    }
    Some(OVERLAY_BG)
}

fn sample_name_entry_overlay(session: &BadgerMazeSession, x: u32, my: u32) -> Option<Color> {
    const BOX_W: u32 = 248;
    const BOX_H: u32 = 148;
    const BORDER: u32 = 2;
    const SLOT_W: u32 = 26;
    const SLOT_H: u32 = 30;
    const SLOT_GAP: u32 = 6;
    const SLOTS_TOTAL_W: u32 =
        (MAX_PLAYER_NAME_LEN as u32) * SLOT_W + ((MAX_PLAYER_NAME_LEN as u32) - 1) * SLOT_GAP;
    const SLOTS_X0: u32 = (BOX_W - SLOTS_TOTAL_W) / 2;
    const SLOTS_Y0: u32 = 70;

    let box_x = (u32::from(SURFACE_WIDTH) - BOX_W) / 2;
    let box_y = (u32::from(MAZE_HEIGHT) - BOX_H) / 2;
    if x < box_x || x >= box_x + BOX_W || my < box_y || my >= box_y + BOX_H {
        return None;
    }

    let lx = x - box_x;
    let ly = my - box_y;
    if !(BORDER..BOX_W - BORDER).contains(&lx) || !(BORDER..BOX_H - BORDER).contains(&ly) {
        return Some(PLAYER_COLOR);
    }

    let strings = BadgerMazeStrings::for_language(session.language());

    // Title ("NEW HIGH SCORE!" / "NEUER REKORD!") at scale 2.
    let title = strings.entry_title().as_bytes();
    let title_x = (BOX_W.saturating_sub(text_pixel_width(title.len(), 2))) / 2;
    if sample_text(title, title_x, 12, 2, lx, ly) {
        return Some(PLAYER_COLOR);
    }

    // Achieved score line (`SCORE 001250`).
    let score_label = strings.hud_score().as_bytes();
    let digits = format_u32_6(session.score());
    let mut score_line = [b' '; 14];
    let sl = score_label.len().min(7);
    score_line[..sl].copy_from_slice(&score_label[..sl]);
    score_line[sl] = b' ';
    score_line[sl + 1..sl + 7].copy_from_slice(&digits);
    let score_len = sl + 7;
    let score_x = (BOX_W.saturating_sub(text_pixel_width(score_len, 1))) / 2;
    if sample_text(&score_line[..score_len], score_x, 34, 1, lx, ly) {
        return Some(HUD_VALUE);
    }

    // Prompt ("ENTER YOUR NAME" / "NAME EINGEBEN").
    let prompt = strings.entry_prompt().as_bytes();
    let prompt_x = (BOX_W.saturating_sub(text_pixel_width(prompt.len(), 1))) / 2;
    if sample_text(prompt, prompt_x, 48, 1, lx, ly) {
        return Some(HUD_LABEL);
    }

    // 6 interactive character boxes with active cursor highlight + up/down arrows.
    let entry = session.name_entry();
    let chars = entry.chars();
    let cursor = entry.cursor();
    for (i, &ch) in chars.iter().enumerate() {
        let sx = SLOTS_X0 + (i as u32) * (SLOT_W + SLOT_GAP);
        let is_active = i == cursor;
        if is_active {
            // Up triangle above active slot (`ly = 62..66`) and down triangle below (`ly = 104..108`).
            let cx = sx + SLOT_W / 2;
            if (62..66).contains(&ly) {
                let half = ly - 62;
                if lx + half >= cx && lx <= cx + half {
                    return Some(PLAYER_COLOR);
                }
            }
            if (104..108).contains(&ly) {
                let half = 107 - ly;
                if lx + half >= cx && lx <= cx + half {
                    return Some(PLAYER_COLOR);
                }
            }
        }
        if (sx..sx + SLOT_W).contains(&lx) && (SLOTS_Y0..SLOTS_Y0 + SLOT_H).contains(&ly) {
            let bx = lx - sx;
            let by = ly - SLOTS_Y0;
            let b_thick = if is_active { 2 } else { 1 };
            if bx < b_thick || bx >= SLOT_W - b_thick || by < b_thick || by >= SLOT_H - b_thick {
                return Some(if is_active {
                    PLAYER_COLOR
                } else {
                    SLOT_BORDER_IDLE
                });
            }
            let glyph_x0 = (SLOT_W - 10) / 2;
            let glyph_y0 = (SLOT_H - 14) / 2;
            if ch != b' ' && sample_text(&[ch], glyph_x0, glyph_y0, 2, bx, by) {
                return Some(if is_active { PLAYER_COLOR } else { HUD_VALUE });
            }
            return Some(if is_active {
                SLOT_BG_ACTIVE
            } else {
                SLOT_BG_IDLE
            });
        }
    }

    // Bottom confirm hint ("OK: START / ENTER").
    let hint = strings.entry_hint().as_bytes();
    let hint_x = (BOX_W.saturating_sub(text_pixel_width(hint.len(), 1))) / 2;
    if sample_text(hint, hint_x, 126, 1, lx, ly) {
        return Some(HUD_LABEL);
    }

    Some(OVERLAY_BG)
}

fn sample_game_over_hall_overlay(session: &BadgerMazeSession, x: u32, my: u32) -> Option<Color> {
    const BOX_W: u32 = 248;
    const BOX_H: u32 = 166;
    const BORDER: u32 = 2;

    let box_x = (u32::from(SURFACE_WIDTH) - BOX_W) / 2;
    let box_y = (u32::from(MAZE_HEIGHT) - BOX_H) / 2;
    if x < box_x || x >= box_x + BOX_W || my < box_y || my >= box_y + BOX_H {
        return None;
    }

    let lx = x - box_x;
    let ly = my - box_y;
    if !(BORDER..BOX_W - BORDER).contains(&lx) || !(BORDER..BOX_H - BORDER).contains(&ly) {
        return Some(GAME_OVER_COLOR);
    }

    let strings = BadgerMazeStrings::for_language(session.language());

    // Big red "GAME OVER" header (scale 3).
    let title = b"GAME OVER";
    let title_x = (BOX_W.saturating_sub(text_pixel_width(title.len(), 3))) / 2;
    if sample_text(title, title_x, 12, 3, lx, ly) {
        return Some(GAME_OVER_COLOR);
    }

    // "HIGH SCORES" subtitle + thin divider.
    let hall = strings.hall_title().as_bytes();
    let hall_x = (BOX_W.saturating_sub(text_pixel_width(hall.len(), 1))) / 2;
    if sample_text(hall, hall_x, 42, 1, lx, ly) {
        return Some(PLAYER_COLOR);
    }
    if ly == 53 && (16..BOX_W - 16).contains(&lx) {
        return Some(OVERLAY_DIVIDER);
    }

    // Top-5 Hall of Fame rows (`1. PLAYER  012400  L02`).
    let entries = session.high_scores().entries();
    let highlight = session.last_high_score_rank();
    for (idx, slot) in entries.iter().enumerate().take(HIGH_SCORE_SLOTS) {
        let Some(entry) = slot else {
            break;
        };
        let row_y = 60 + (idx as u32) * 16;
        if ly >= row_y && ly < row_y + 7 {
            let mut row = [b' '; 22];
            row[0] = b'1' + (idx as u8);
            row[1] = b'.';
            let name_val = entry.name();
            let name = name_val.as_str().as_bytes();
            let nlen = name.len().min(MAX_PLAYER_NAME_LEN);
            row[3..3 + nlen].copy_from_slice(&name[..nlen]);
            let digits = format_u32_6(entry.score());
            row[11..17].copy_from_slice(&digits);
            row[19] = b'L';
            let lvl = format_u16_2(entry.level());
            row[20..22].copy_from_slice(&lvl);

            let row_x = (BOX_W.saturating_sub(text_pixel_width(row.len(), 1))) / 2;
            if sample_text(&row, row_x, row_y, 1, lx, ly) {
                let color = if highlight == Some(idx) {
                    PLAYER_COLOR
                } else if idx == 0 {
                    HUD_VALUE
                } else {
                    HUD_LABEL
                };
                return Some(color);
            }
        }
    }

    // Bottom restart prompt.
    let hint = strings.restart_hint().as_bytes();
    let hint_x = (BOX_W.saturating_sub(text_pixel_width(hint.len(), 1))) / 2;
    if sample_text(hint, hint_x, 148, 1, lx, ly) {
        return Some(HUD_LABEL);
    }

    Some(OVERLAY_BG)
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

        if y < u32::from(HUD_HEIGHT) {
            return sample_hud(self, x, y);
        }

        let my = y - u32::from(HUD_HEIGHT);
        if let Some(pixel) = sample_phase_overlay(self, x, my) {
            return pixel;
        }

        let px = x as i16;
        let py = my as i16;
        let color = self
            .sample_actor(px, py)
            .unwrap_or_else(|| self.sample_maze(TilePixel::from_surface(x, my)));

        if has_phase_overlay(self.phase()) {
            dim_color(color)
        } else {
            color
        }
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
        if y < u32::from(HUD_HEIGHT) {
            if y == u32::from(HUD_HEIGHT) - 1 {
                row_out.fill(HUD_BORDER);
            } else if !(3..10).contains(&y) && !(13..20).contains(&y) {
                row_out.fill(HUD_BG);
            } else {
                for (i, slot) in row_out.iter_mut().enumerate() {
                    *slot = sample_hud(self, x_start + i as u32, y);
                }
            }
            return;
        }

        let my = y - u32::from(HUD_HEIGHT);
        let x0 = x_start as usize;
        let x_end = x0 + valid_len;
        let row = (my >> 4) as usize;
        let ly = (my & 15) as u8;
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
        let py = my as i16;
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
                        if let Some(c) = sample_ghost(*ghost, px as i16, py, tick, fright) {
                            row_out[px - x0] = c;
                        }
                    }
                }
            }
        }

        // 3. Optional centered phase overlay (Paused / NameEntry / GameOver) + maze dimming.
        if has_phase_overlay(self.phase()) {
            for (i, slot) in row_out.iter_mut().enumerate() {
                let px = x_start + i as u32;
                *slot = sample_phase_overlay(self, px, my).unwrap_or_else(|| dim_color(*slot));
            }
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

        // Also verify Paused overlay + sub-row offset slicing.
        session.toggle_pause();
        let mut sub_buf = [BG_COLOR; 113];
        for y in (0..u32::from(SURFACE_HEIGHT)).step_by(7) {
            session.sample_row(BADGER_MAZE_SURFACE_ID, 23, y, &mut sub_buf);
            for (i, &got) in sub_buf.iter().enumerate() {
                let x = 23 + i as u32;
                let expected = session.sample(BADGER_MAZE_SURFACE_ID, x, y);
                assert_eq!(got, expected, "paused mismatch at ({x}, {y})");
            }
        }
    }
}
