//! Zero-allocation procedural synthwave [`MediaSurfaceSource`] renderer and declarative
//! [`GameHud`] publisher for [`BadgerCyclesSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_abi::LanguageTag;
use badger_compositor::{
    Color, GameHud, HudLeaderboardRow, HudMetric, HudOverlay, HudSidebarBoard, HudText,
    MediaSurfaceSource, HUD_LABEL, HUD_VALUE, MAX_HUD_SIDEBAR_ROWS,
};

use crate::arena::{
    player_palette, Arena, CellState, Cycle, Direction, ARENA_COLS, ARENA_ROWS, CELL_SIZE,
    MAX_PLAYERS, PLAYER_PALETTES, SURFACE_HEIGHT, SURFACE_WIDTH,
};
use crate::engine::{BadgerCyclesSession, GamePhase, TARGET_WINS};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Cycles (`"BCYC"`).
pub const BADGER_CYCLES_SURFACE_ID: u32 = 0x4243_5943;

const BORDER_BRIGHT: Color = Color::rgb(0x38, 0xD8, 0xFF);
const BORDER_GLOW: Color = Color::rgb(0x18, 0x4A, 0x82);
const GRID_MAJOR: Color = Color::rgb(0x18, 0x16, 0x42);
const GRID_MINOR_DOT: Color = Color::rgb(0x13, 0x12, 0x34);
const HEADLIGHT_WHITE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const VISOR_DARK: Color = Color::rgb(0x09, 0x0E, 0x20);
const TIRE_DARK: Color = Color::rgb(0x14, 0x18, 0x26);
const CHROME_BAR: Color = Color::rgb(0xD8, 0xE6, 0xF8);
const GRIP_DARK: Color = Color::rgb(0x1A, 0x1E, 0x30);
const RIDER_SUIT: Color = Color::rgb(0x1C, 0x22, 0x38);
const EXHAUST_METAL: Color = Color::rgb(0x70, 0x7E, 0x96);
const TURBO_FLAME: Color = Color::rgb(0xFF, 0xD4, 0x38);
const BADGE_BG: Color = Color::rgb(0x08, 0x0A, 0x1C);
const SPARK_WHITE: Color = Color::rgb(0xFF, 0xFC, 0xF0);
const SPARK_GOLD: Color = Color::rgb(0xFF, 0xC8, 0x2A);

/// Duration in simulation ticks of the opening pulsing target beacon around human cycles.
const SPAWN_BEACON_TICKS: u16 = 40;

impl MediaSurfaceSource for BadgerCyclesSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_CYCLES_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return synthwave_backdrop(0, 0);
        }

        // Bright neon arena border framing the 320×240 grid.
        if x == 0 || x + 1 == SURFACE_WIDTH || y == 0 || y + 1 == SURFACE_HEIGHT {
            return BORDER_BRIGHT;
        }
        if x == 1 || x + 2 == SURFACE_WIDTH || y == 1 || y + 2 == SURFACE_HEIGHT {
            return BORDER_GLOW;
        }

        let is_de = self.language() == LanguageTag::DE;
        let single_human = self.human_count() == 1;

        // Floating "DU" / "YOU" / "P1..P4" badges sit on top so players never lose track of their bike.
        for (i, cycle) in self.cycles().iter().enumerate() {
            if cycle.is_alive() && self.is_human(i) {
                if let Some(c) = sample_human_badge(cycle, single_human, is_de, x, y) {
                    return c;
                }
            }
        }

        // Animated crash spark bursts sit on top of trails.
        for cycle in self.cycles() {
            if let Some(spark) = sample_crash_spark(cycle, x, y) {
                return spark;
            }
        }

        // Full top-down motorcycle + rider sprites (16×11 px) take priority over trails.
        for cycle in self.cycles() {
            if cycle.is_alive() {
                if let Some(c) = sample_cycle_sprite(cycle, x, y) {
                    return c;
                }
            }
        }

        // Opening pulsing lock-on beacon around human player cycle(s) at round start.
        if self.round_ticks() < SPAWN_BEACON_TICKS {
            for (i, cycle) in self.cycles().iter().enumerate() {
                if cycle.is_alive() && self.is_human(i) {
                    if let Some(c) = sample_spawn_beacon(cycle, self.round_ticks(), x, y) {
                        return c;
                    }
                }
            }
        }

        let col = (x / CELL_SIZE) as usize;
        let row = (y / CELL_SIZE) as usize;
        let lx = x % CELL_SIZE;
        let ly = y % CELL_SIZE;

        // Glowing neon light trails with connected centerline cores.
        if let CellState::Trail(owner) = self.arena().cell(col, row) {
            return sample_trail_pixel(self.arena(), col, row, owner, lx, ly);
        }

        // Subtle forward headlight beam cone on open floor ahead of alive motorcycles.
        for cycle in self.cycles() {
            if cycle.is_alive() {
                if let Some(c) = sample_headlight_beam(cycle, x, y) {
                    return c;
                }
            }
        }

        synthwave_backdrop(x, y)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_CYCLES_SURFACE_ID {
            return None;
        }

        let hud = GameHud::empty().with_sidebar(self.build_sidebar());
        let is_de = self.language() == LanguageTag::DE;

        Some(match self.phase() {
            GamePhase::Playing => hud,
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: PLAYER_PALETTES[0].neon,
            }),
            GamePhase::RoundOver { winner, .. } => {
                let (title, accent) = match winner {
                    Some(w) => (round_winner_title(w, is_de), player_palette(w).neon),
                    None => (
                        if is_de { "UNENTSCHIEDEN" } else { "DRAW ROUND" },
                        PLAYER_PALETTES[2].neon,
                    ),
                };
                hud.with_overlay(HudOverlay::Banner {
                    title: HudText::from_str_lossy(title),
                    accent,
                })
            }
            GamePhase::MatchOver { champion } => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(champion_title(champion, is_de)),
                accent: player_palette(champion).neon,
            }),
        })
    }
}

impl BadgerCyclesSession {
    fn build_sidebar(&self) -> HudSidebarBoard {
        let is_de = self.language() == LanguageTag::DE;
        let single_human = self.human_count() == 1;
        let round_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "RUNDE" } else { "ROUND" }),
            HudText::from_u16_2(u16::from(self.round())),
            HUD_LABEL,
            PLAYER_PALETTES[0].neon,
        );
        let alive_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "AKTIV" } else { "ALIVE" }),
            HudText::from_u16_2(self.alive_count() as u16),
            HUD_LABEL,
            HUD_VALUE,
        );
        let goal_metric = HudMetric::new(
            HudText::from_str_lossy(if is_de { "ZIEL" } else { "GOAL" }),
            HudText::from_u16_2(u16::from(TARGET_WINS)),
            PLAYER_PALETTES[2].neon,
            PLAYER_PALETTES[2].neon,
        );

        let mut rows: [Option<HudLeaderboardRow>; MAX_HUD_SIDEBAR_ROWS] =
            [None; MAX_HUD_SIDEBAR_ROWS];
        let wins = self.wins();
        for i in 0..MAX_PLAYERS {
            let human = self.is_human(i);
            let label = player_row_label(i, human, single_human, is_de);
            rows[i] = Some(HudLeaderboardRow::new(
                (i + 1) as u8,
                HudText::from_str_lossy(label),
                u32::from(wins[i]),
                u16::from(self.round()),
                human,
            ));
        }

        HudSidebarBoard::new(
            HudText::from_str_lossy("BADGER CYCLES"),
            rows,
            PLAYER_PALETTES[0].neon,
        )
        .with_metric(round_metric)
        .with_metric(alive_metric)
        .with_metric(goal_metric)
    }
}

/// Deep synthwave indigo backdrop with subtle vertical tint and glowing gridlines.
fn synthwave_backdrop(x: u32, y: u32) -> Color {
    if x.is_multiple_of(20) || y.is_multiple_of(20) {
        return GRID_MAJOR;
    }
    if x.is_multiple_of(CELL_SIZE) && y.is_multiple_of(CELL_SIZE) {
        return GRID_MINOR_DOT;
    }
    let grad = (y / 30) as u8;
    Color::rgb(0x07 + (grad / 2), 0x05 + (grad / 4), 0x16 + grad)
}

/// Samples a glowing connected neon ribbon pixel inside a `5×5` trail cell.
fn sample_trail_pixel(arena: &Arena, col: usize, row: usize, owner: u8, lx: u32, ly: u32) -> Color {
    let pal = player_palette(owner);
    let same_left = col > 0 && arena.cell(col - 1, row) == CellState::Trail(owner);
    let same_right = col + 1 < ARENA_COLS && arena.cell(col + 1, row) == CellState::Trail(owner);
    let same_up = row > 0 && arena.cell(col, row - 1) == CellState::Trail(owner);
    let same_down = row + 1 < ARENA_ROWS && arena.cell(col, row + 1) == CellState::Trail(owner);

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

/// Transforms world pixel `(x, y)` into cycle-local `(fx, fy)` coordinates where
/// `+fx` points forward along `cycle.dir()` and `fy` is lateral (`0` = centerline).
const fn to_cycle_local(cycle: &Cycle, x: u32, y: u32) -> (i32, i32) {
    let cx = (cycle.col() as i32) * (CELL_SIZE as i32) + 2;
    let cy = (cycle.row() as i32) * (CELL_SIZE as i32) + 2;
    let dx = x as i32 - cx;
    let dy = y as i32 - cy;
    match cycle.dir() {
        Direction::Right => (dx, dy),
        Direction::Left => (-dx, -dy),
        Direction::Down => (dy, -dx),
        Direction::Up => (-dy, dx),
    }
}

/// Samples a `16×11` pixel top-down futuristic motorcycle + rider sprite centered on `cycle`:
/// front & rear tires with neon rims, wide chrome handlebars with grips, rider helmet + visor +
/// arms gripping the bars, sculpted neon fairing, headlight, and twin rear exhaust pipes.
const fn sample_cycle_sprite(cycle: &Cycle, x: u32, y: u32) -> Option<Color> {
    let (fx, fy) = to_cycle_local(cycle, x, y);
    if fx < -11 || fx > 4 || fy < -5 || fy > 5 {
        return None;
    }

    let ay = fy.abs();
    let pal = player_palette(cycle.id());

    // Front tire (`fx = +2..+4`, `ay <= 1`) with glowing neon rim center.
    if fx == 4 && ay == 0 {
        return Some(TIRE_DARK);
    }
    if fx == 3 && ay <= 1 {
        return Some(if ay == 0 { pal.neon } else { TIRE_DARK });
    }
    if fx == 2 && ay <= 1 {
        return Some(TIRE_DARK);
    }

    // Front nose: bright headlight lens (`fx = +1, ay = 0`), chrome forks (`ay = 1`), fairing tip (`ay = 2`).
    if fx == 1 {
        return match ay {
            0 => Some(HEADLIGHT_WHITE),
            1 => Some(CHROME_BAR),
            2 => Some(pal.glow),
            _ => None,
        };
    }

    // Wide motorcycle handlebars (`fx = 0`): rubber grips at tips (`ay = 5`), chrome bars (`ay = 3..=4`),
    // front fairing & tank highlight (`ay = 0..=2`).
    if fx == 0 {
        return match ay {
            0 => Some(pal.core),
            1 | 2 => Some(pal.neon),
            3 | 4 => Some(CHROME_BAR),
            5 => Some(GRIP_DARK),
            _ => None,
        };
    }

    // Rider arms reaching forward (`fx = -1`, `ay = 3..=4`) + fuel tank (`ay = 0..=2`).
    if fx == -1 {
        return match ay {
            0 | 1 => Some(pal.core),
            2 => Some(pal.neon),
            3 | 4 => Some(RIDER_SUIT),
            _ => None,
        };
    }

    // Rider helmet visor facing forward (`fx = -2`, `ay <= 1`), fairing (`ay = 2`), arms (`ay = 3`).
    if fx == -2 {
        return match ay {
            0 | 1 => Some(VISOR_DARK),
            2 => Some(pal.neon),
            3 => Some(RIDER_SUIT),
            _ => None,
        };
    }

    // Rider helmet crown (`fx = -3`, `ay <= 1`) + dark racing shoulders (`ay = 2..=3`).
    if fx == -3 {
        return match ay {
            0 => Some(HEADLIGHT_WHITE),
            1 => Some(pal.core),
            2 | 3 => Some(RIDER_SUIT),
            _ => None,
        };
    }

    // Back of helmet (`fx = -4`, `ay = 0`) + fairing & rider shoulders (`ay = 1..=2`).
    if fx == -4 {
        return match ay {
            0 => Some(pal.core),
            1 => Some(pal.neon),
            2 => Some(RIDER_SUIT),
            _ => None,
        };
    }

    // Seat & mid-chassis fairing (`fx = -5`).
    if fx == -5 {
        return match ay {
            0 | 1 => Some(pal.neon),
            2 => Some(pal.glow),
            _ => None,
        };
    }

    // Rear tail cowling (`fx = -7..=-6`).
    if fx == -6 {
        return match ay {
            0 | 1 => Some(pal.core),
            2 => Some(pal.neon),
            _ => None,
        };
    }
    if fx == -7 {
        return match ay {
            0 => Some(pal.core),
            1 | 2 => Some(pal.neon),
            _ => None,
        };
    }

    // Rear tire (`fx = -10..=-8`, `ay <= 1`) with neon rim + twin metallic exhaust pipes (`ay = 2`).
    if fx == -8 {
        return match ay {
            0 | 1 => Some(TIRE_DARK),
            2 => Some(pal.glow),
            _ => None,
        };
    }
    if fx == -9 {
        return match ay {
            0 => Some(pal.neon),
            1 => Some(TIRE_DARK),
            2 => Some(EXHAUST_METAL),
            _ => None,
        };
    }
    if fx == -10 {
        return match ay {
            0 | 1 => Some(TIRE_DARK),
            2 => Some(EXHAUST_METAL),
            _ => None,
        };
    }

    // Twin turbo afterburner flames shooting from the rear exhaust pipes (`fx = -11, ay = 2`).
    if fx == -11 && ay == 2 && cycle.is_turbo_active() {
        return Some(TURBO_FLAME);
    }

    None
}

/// Samples a subtle forward headlight beam glow on empty floor cells ahead of the front tire.
const fn sample_headlight_beam(cycle: &Cycle, x: u32, y: u32) -> Option<Color> {
    let (fx, fy) = to_cycle_local(cycle, x, y);
    if fx < 5 || fx > 8 {
        return None;
    }
    let ay = fy.abs();
    let max_spread = if fx <= 6 { 1 } else { 2 };
    if ay > max_spread {
        return None;
    }
    let pal = player_palette(cycle.id());
    if fx == 5 && ay == 0 {
        Some(pal.core)
    } else if fx <= 6 || (fx + ay) % 2 == 0 {
        Some(pal.glow)
    } else {
        None
    }
}

/// Samples an opening pulsing lock-on target beacon around a human-controlled motorcycle so the
/// player immediately spots their own cycle when each round launches.
const fn sample_spawn_beacon(cycle: &Cycle, round_ticks: u16, x: u32, y: u32) -> Option<Color> {
    let cx = (cycle.col() as i32) * (CELL_SIZE as i32) + 2;
    let cy = (cycle.row() as i32) * (CELL_SIZE as i32) + 2;
    let dx = (x as i32 - cx).abs();
    let dy = (y as i32 - cy).abs();
    let max_d = if dx > dy { dx } else { dy };

    // Pulse radius smoothly between 12 and 17 pixels.
    let phase = (round_ticks % 12) as i32;
    let pulse = if phase < 6 { phase } else { 11 - phase };
    let radius = 12 + pulse;

    if max_d != radius {
        return None;
    }

    // Draw crisp corner target brackets rather than a solid box so the arena stays readable.
    let min_d = if dx < dy { dx } else { dy };
    if min_d < radius - 4 {
        return None;
    }

    let pal = player_palette(cycle.id());
    if (round_ticks & 2) == 0 {
        Some(HEADLIGHT_WHITE)
    } else {
        Some(pal.neon)
    }
}

/// Samples a compact floating player-ID badge (`"DU"` / `"YOU"` in single-player, `"P1"`..`"P4"`
/// in multi-player) with a small pointer chevron aimed directly at the human player's motorcycle.
const fn sample_human_badge(
    cycle: &Cycle,
    single_human: bool,
    is_de: bool,
    x: u32,
    y: u32,
) -> Option<Color> {
    let cx = (cycle.col() as i32) * (CELL_SIZE as i32) + 2;
    let cy = (cycle.row() as i32) * (CELL_SIZE as i32) + 2;

    // 3 glyphs for "YOU" (15px wide), 2 glyphs for "DU" / "P1..P4" (11px wide).
    let is_three_char = single_human && !is_de;
    let badge_w: i32 = if is_three_char { 15 } else { 11 };
    let badge_h: i32 = 9;
    let half_w = badge_w / 2;

    let bx = clamp_i32(cx, half_w + 3, SURFACE_WIDTH as i32 - half_w - 4);
    let above = cy > 23;
    let top_y = if above { cy - 19 } else { cy + 11 };

    let px = x as i32;
    let py = y as i32;
    let pal = player_palette(cycle.id());

    // Small 2-row pointer chevron between the badge and the motorcycle.
    let arrow_y0 = if above { top_y + badge_h } else { top_y - 1 };
    let arrow_y1 = if above {
        top_y + badge_h + 1
    } else {
        top_y - 2
    };
    if py == arrow_y0 && (px - bx).abs() <= 1 {
        return Some(pal.neon);
    }
    if py == arrow_y1 && px == bx {
        return Some(HEADLIGHT_WHITE);
    }

    let lx = px - (bx - half_w);
    let ly = py - top_y;
    if lx < 0 || lx >= badge_w || ly < 0 || ly >= badge_h {
        return None;
    }

    // 1-pixel neon pill border (rounded corners omitted for crispness).
    let on_edge_x = lx == 0 || lx == badge_w - 1;
    let on_edge_y = ly == 0 || ly == badge_h - 1;
    if on_edge_x && on_edge_y {
        return None;
    }
    if on_edge_x || on_edge_y {
        return Some(pal.neon);
    }

    // Inner 3×5 pixel glyphs starting at (lx = 2, ly = 2).
    if ly >= 2 && ly <= 6 && lx >= 2 && lx <= badge_w - 3 {
        let gx = lx - 2;
        let gy = (ly - 2) as u8;
        let lit = if single_human {
            if is_de {
                sample_two_glyphs(b'D', b'U', gx, gy)
            } else {
                sample_three_glyphs(b'Y', b'O', b'U', gx, gy)
            }
        } else {
            let digit = b'1' + (cycle.id() % 4);
            sample_two_glyphs(b'P', digit, gx, gy)
        };
        if lit {
            return Some(HEADLIGHT_WHITE);
        }
    }

    Some(BADGE_BG)
}

const fn clamp_i32(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo {
        lo
    } else if v > hi {
        hi
    } else {
        v
    }
}

const fn sample_two_glyphs(c0: u8, c1: u8, gx: i32, gy: u8) -> bool {
    if gx >= 0 && gx < 3 {
        glyph_3x5(c0, gx as u8, gy)
    } else if gx >= 4 && gx < 7 {
        glyph_3x5(c1, (gx - 4) as u8, gy)
    } else {
        false
    }
}

const fn sample_three_glyphs(c0: u8, c1: u8, c2: u8, gx: i32, gy: u8) -> bool {
    if gx >= 0 && gx < 3 {
        glyph_3x5(c0, gx as u8, gy)
    } else if gx >= 4 && gx < 7 {
        glyph_3x5(c1, (gx - 4) as u8, gy)
    } else if gx >= 8 && gx < 11 {
        glyph_3x5(c2, (gx - 8) as u8, gy)
    } else {
        false
    }
}

/// Compact `3×5` bitmap font for floating human-player arena badges (`DU`, `YOU`, `P1..P4`).
const fn glyph_3x5(ch: u8, gx: u8, gy: u8) -> bool {
    let rows: [u8; 5] = match ch {
        b'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        b'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        b'Y' => [0b101, 0b101, 0b010, 0b010, 0b010],
        b'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
        b'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        b'1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        b'2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        b'3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        b'4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        _ => [0; 5],
    };
    if gy >= 5 || gx >= 3 {
        return false;
    }
    ((rows[gy as usize] >> (2 - gx)) & 1) != 0
}

/// Samples an expanding spark burst centered on a recently crashed cycle.
const fn sample_crash_spark(cycle: &Cycle, x: u32, y: u32) -> Option<Color> {
    let ticks = cycle.crash_ticks();
    if ticks == 0 {
        return None;
    }
    let cx = (cycle.col() as i32) * (CELL_SIZE as i32) + 2;
    let cy = (cycle.row() as i32) * (CELL_SIZE as i32) + 2;
    let dx = (x as i32 - cx).abs();
    let dy = (y as i32 - cy).abs();
    let max_d = if dx > dy { dx } else { dy };

    let radius = 3 + ((16 - ticks) as i32) / 2;
    if max_d > radius {
        return None;
    }

    let on_ray = dx == 0 || dy == 0 || dx == dy;
    if !on_ray {
        return None;
    }

    let pal = player_palette(cycle.id());
    if max_d <= 2 {
        Some(SPARK_WHITE)
    } else if max_d + 2 >= radius {
        Some(if (ticks & 1) == 0 {
            SPARK_GOLD
        } else {
            pal.neon
        })
    } else if (max_d + ticks as i32) % 2 == 0 {
        Some(pal.core)
    } else {
        None
    }
}

const fn player_row_label(
    slot: usize,
    human: bool,
    single_human: bool,
    is_de: bool,
) -> &'static str {
    if human && single_human {
        return match (slot, is_de) {
            (0, true) => "DU (CYAN)",
            (0, false) => "YOU (CYAN)",
            (1, true) => "DU (PINK)",
            (1, false) => "YOU (PINK)",
            (2, true) => "DU (GOLD)",
            (2, false) => "YOU (GOLD)",
            (3, true) => "DU (GRUEN)",
            _ => "YOU (LIME)",
        };
    }
    match (slot, human, is_de) {
        (0, true, _) => "P1 CYAN",
        (0, false, _) => "P1 CPU",
        (1, true, _) => "P2 PINK",
        (1, false, _) => "P2 CPU",
        (2, true, _) => "P3 GOLD",
        (2, false, _) => "P3 CPU",
        (3, true, true) => "P4 GRUEN",
        (3, true, false) => "P4 LIME",
        _ => "P4 CPU",
    }
}

const fn round_winner_title(winner: u8, is_de: bool) -> &'static str {
    match (winner, is_de) {
        (0, true) => "P1 GEWINNT",
        (1, true) => "P2 GEWINNT",
        (2, true) => "P3 GEWINNT",
        (3, true) => "P4 GEWINNT",
        (0, false) => "P1 WINS",
        (1, false) => "P2 WINS",
        (2, false) => "P3 WINS",
        _ => "P4 WINS",
    }
}

const fn champion_title(champion: u8, is_de: bool) -> &'static str {
    match (champion, is_de) {
        (0, true) => "P1 SIEGER!",
        (1, true) => "P2 SIEGER!",
        (2, true) => "P3 SIEGER!",
        (3, true) => "P4 SIEGER!",
        (0, false) => "P1 CHAMPION!",
        (1, false) => "P2 CHAMPION!",
        (2, false) => "P3 CHAMPION!",
        _ => "P4 CHAMPION!",
    }
}
