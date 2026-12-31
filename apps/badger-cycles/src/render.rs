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
const VISOR_DARK: Color = Color::rgb(0x0B, 0x10, 0x24);
const SPARK_WHITE: Color = Color::rgb(0xFF, 0xFC, 0xF0);
const SPARK_GOLD: Color = Color::rgb(0xFF, 0xC8, 0x2A);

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

        // Animated crash spark bursts sit on top of trails.
        for cycle in self.cycles() {
            if let Some(spark) = sample_crash_spark(cycle, x, y) {
                return spark;
            }
        }

        let col = (x / CELL_SIZE) as usize;
        let row = (y / CELL_SIZE) as usize;
        let lx = x % CELL_SIZE;
        let ly = y % CELL_SIZE;

        // Alive light-cycle nose sprites take priority over their current trail cell.
        for cycle in self.cycles() {
            if cycle.is_alive()
                && usize::from(cycle.col()) == col
                && usize::from(cycle.row()) == row
            {
                if let Some(c) = sample_cycle_sprite(cycle, lx, ly) {
                    return c;
                }
            }
        }

        // Glowing neon light trails with connected centerline cores.
        if let CellState::Trail(owner) = self.arena().cell(col, row) {
            return sample_trail_pixel(self.arena(), col, row, owner, lx, ly);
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
        let cycles = self.cycles();
        for i in 0..MAX_PLAYERS {
            let label = player_row_label(i, self.is_human(i), is_de);
            rows[i] = Some(HudLeaderboardRow::new(
                (i + 1) as u8,
                HudText::from_str_lossy(label),
                u32::from(wins[i]),
                u16::from(self.round()),
                cycles[i].is_alive(),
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

/// Samples an oriented `5×5` light-cycle nose sprite with headlight and dark cockpit visor.
const fn sample_cycle_sprite(cycle: &Cycle, lx: u32, ly: u32) -> Option<Color> {
    // Rotate local coordinates into canonical "facing Right" frame (`fx = forward 0..5`, `fy = lateral 0..5`).
    let (fx, fy) = match cycle.dir() {
        Direction::Right => (lx, ly),
        Direction::Left => (4 - lx, ly),
        Direction::Down => (ly, lx),
        Direction::Up => (4 - ly, lx),
    };

    let pal = player_palette(cycle.id());

    // Leading nose headlight pixel.
    if fx == 4 && fy == 2 {
        return Some(HEADLIGHT_WHITE);
    }
    // Tapered nose shoulders.
    if fx == 3 && fy >= 1 && fy <= 3 {
        return Some(if fy == 2 { pal.core } else { pal.neon });
    }
    // Cockpit visor + side fairings.
    if fx == 2 {
        return Some(if fy == 2 {
            VISOR_DARK
        } else if fy == 1 || fy == 3 {
            pal.neon
        } else {
            pal.glow
        });
    }
    // Rear engine cowling.
    if fx == 1 && fy >= 1 && fy <= 3 {
        return Some(if fy == 2 { pal.core } else { pal.neon });
    }
    // Exhaust flare when turbo boost is active.
    if fx == 0 && fy == 2 {
        return Some(if cycle.is_turbo_active() {
            HEADLIGHT_WHITE
        } else {
            pal.core
        });
    }
    None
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

const fn player_row_label(slot: usize, human: bool, is_de: bool) -> &'static str {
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
