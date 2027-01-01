//! Zero-allocation procedural [`MediaSurfaceSource`] surface and declarative [`GameHud`]
//! publisher for [`BadgerDigSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::cave::{
    BadgerState, CaveBug, Direction, Tile, CAVE_COLS, CAVE_ROWS, SURFACE_HEIGHT, SURFACE_WIDTH,
    TILE_SIZE,
};
use crate::engine::{BadgerDigSession, GamePhase};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Dig (`"BDIG"`).
pub const BADGER_DIG_SURFACE_ID: u32 = 0x4244_4947;

// Cavern & terrain palette
const CAVERN_BG: Color = Color::rgb(0x11, 0x0F, 0x18);
const CAVERN_SPECK: Color = Color::rgb(0x1A, 0x17, 0x24);

const DIRT_BASE: Color = Color::rgb(0x78, 0x4A, 0x26);
const DIRT_MID: Color = Color::rgb(0x64, 0x3B, 0x1D);
const DIRT_DARK: Color = Color::rgb(0x46, 0x27, 0x12);
const DIRT_PEBBLE: Color = Color::rgb(0xA6, 0x74, 0x4A);
const DIRT_PEBBLE_HI: Color = Color::rgb(0xC2, 0x92, 0x64);

const STEEL_LIGHT: Color = Color::rgb(0x94, 0xA6, 0xBC);
const STEEL_MID: Color = Color::rgb(0x5C, 0x6C, 0x80);
const STEEL_DARK: Color = Color::rgb(0x32, 0x3C, 0x4A);
const STEEL_RIVET_HI: Color = Color::rgb(0xBC, 0xCC, 0xDE);
const STEEL_RIVET_LO: Color = Color::rgb(0x22, 0x2A, 0x34);

const BRICK_HI: Color = Color::rgb(0xB4, 0x5A, 0x44);
const BRICK_MID: Color = Color::rgb(0x8C, 0x40, 0x30);
const BRICK_DARK: Color = Color::rgb(0x66, 0x2C, 0x20);
const BRICK_MORTAR: Color = Color::rgb(0x2C, 0x1A, 0x18);

const BOULDER_SPEC: Color = Color::rgb(0xD2, 0xDA, 0xE4);
const BOULDER_LIGHT: Color = Color::rgb(0x9C, 0xA6, 0xB4);
const BOULDER_MID: Color = Color::rgb(0x70, 0x78, 0x86);
const BOULDER_DARK: Color = Color::rgb(0x46, 0x4C, 0x58);
const BOULDER_SHADOW: Color = Color::rgb(0x28, 0x2C, 0x36);

const GEM_WHITE: Color = Color::rgb(0xF4, 0xFE, 0xFF);
const GEM_BRIGHT: Color = Color::rgb(0x84, 0xF8, 0xFF);
const GEM_CYAN: Color = Color::rgb(0x28, 0xD8, 0xFF);
const GEM_DEEP: Color = Color::rgb(0x0E, 0x7E, 0xB4);
const GEM_EDGE: Color = Color::rgb(0x0A, 0x46, 0x72);

const EXIT_FRAME: Color = Color::rgb(0x68, 0x74, 0x86);
const EXIT_BAR: Color = Color::rgb(0x3C, 0x44, 0x52);
const EXIT_LOCK: Color = Color::rgb(0xB8, 0x6A, 0x24);
const EXIT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x1E);
const EXIT_GLOW: Color = Color::rgb(0xFF, 0xF4, 0xA8);

// Badger hero palette
const BADGER_WHITE: Color = Color::rgb(0xF0, 0xF4, 0xFA);
const BADGER_FUR: Color = Color::rgb(0x7E, 0x86, 0x94);
const BADGER_DARK: Color = Color::rgb(0x1E, 0x22, 0x2C);
const BADGER_NOSE: Color = Color::rgb(0x10, 0x12, 0x18);
const BADGER_EYE: Color = Color::rgb(0xFF, 0xD2, 0x1E);
const BADGER_PAW: Color = Color::rgb(0xD8, 0x9E, 0x66);

// CaveBug enemy palette
const BUG_SHELL_HI: Color = Color::rgb(0xFF, 0x7A, 0x40);
const BUG_SHELL: Color = Color::rgb(0xE8, 0x38, 0x52);
const BUG_SHELL_DARK: Color = Color::rgb(0x8C, 0x18, 0x30);
const BUG_WING: Color = Color::rgb(0xC8, 0xF0, 0xFF);
const BUG_EYE: Color = Color::rgb(0xFF, 0xF0, 0x48);

// HUD overlay accents
const ACCENT_CYAN: Color = Color::rgb(0x28, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x1E);
const GAME_OVER_RED: Color = Color::rgb(0xFF, 0x44, 0x44);

impl MediaSurfaceSource for BadgerDigSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_DIG_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return CAVERN_BG;
        }

        let col = (x / TILE_SIZE) as usize;
        let row = (y / TILE_SIZE) as usize;
        if col >= CAVE_COLS || row >= CAVE_ROWS {
            return CAVERN_BG;
        }

        let lx = x % TILE_SIZE;
        let ly = y % TILE_SIZE;
        let tick = self.anim_tick();

        let badger = self.badger();
        if badger.col() == col && badger.row() == row {
            if let Some(c) = BadgerSprite::new(badger, tick).sample(lx, ly) {
                return c;
            }
        }

        for slot in self.bugs() {
            if let Some(bug) = *slot {
                if bug.col() == col && bug.row() == row {
                    if let Some(c) = CaveBugSprite::new(bug, tick).sample(lx, ly) {
                        return c;
                    }
                }
            }
        }

        CaveTile::new(self.grid().tile(col, row), col, row, tick).sample(lx, ly)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_DIG_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let banner = CaveBanner::new(self.phase(), self.language() == LanguageTag::DE);
        Some(match banner.overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        })
    }
}

/// Deterministic per-tile procedural noise for cavern background speckles and soil pebbles.
struct TileNoise {
    col: usize,
    row: usize,
}

impl TileNoise {
    const fn new(col: usize, row: usize) -> Self {
        Self { col, row }
    }

    #[inline]
    const fn at(&self, lx: u32, ly: u32) -> u32 {
        let mut h = ((self.col as u32).wrapping_mul(374_761_393))
            ^ ((self.row as u32).wrapping_mul(668_265_263))
            ^ (lx.wrapping_mul(2_246_822_519))
            ^ (ly.wrapping_mul(3_266_489_917));
        h ^= h >> 13;
        h = h.wrapping_mul(1_274_126_177);
        h ^ (h >> 16)
    }

    fn cavern_pixel(&self, lx: u32, ly: u32) -> Color {
        if (self.at(lx, ly) & 0x1F) == 0 {
            CAVERN_SPECK
        } else {
            CAVERN_BG
        }
    }
}

/// 16x16 subterranean cave tile surface covering terrain, boulders, gems, and exit portals.
struct CaveTile {
    tile: Tile,
    col: usize,
    row: usize,
    tick: u32,
}

impl CaveTile {
    const fn new(tile: Tile, col: usize, row: usize, tick: u32) -> Self {
        Self {
            tile,
            col,
            row,
            tick,
        }
    }

    fn sample(&self, lx: u32, ly: u32) -> Color {
        match self.tile {
            Tile::Empty => self.noise().cavern_pixel(lx, ly),
            Tile::Dirt => self.dirt(lx, ly),
            Tile::SteelWall => Self::steel_wall(lx, ly),
            Tile::BrickWall => Self::brick_wall(lx, ly),
            Tile::Boulder => self.boulder(lx, ly),
            Tile::Diamond => self.diamond(lx, ly),
            Tile::ExitClosed => Self::exit_closed(lx, ly),
            Tile::ExitOpen => self.exit_open(lx, ly),
        }
    }

    const fn noise(&self) -> TileNoise {
        TileNoise::new(self.col, self.row)
    }

    fn dirt(&self, lx: u32, ly: u32) -> Color {
        let noise = self.noise();
        let h = noise.at(lx, ly);
        // Scattered 2x2 pebbles determined per-tile
        let pebble_seed = noise.at(7, 11);
        let px1 = 2 + (pebble_seed % 11);
        let py1 = 2 + ((pebble_seed >> 4) % 11);
        let px2 = 2 + ((pebble_seed >> 8) % 11);
        let py2 = 2 + ((pebble_seed >> 12) % 11);

        if lx == px1 && ly == py1 {
            return DIRT_PEBBLE_HI;
        }
        if (lx == px1 + 1 && ly == py1) || (lx == px1 && ly == py1 + 1) {
            return DIRT_PEBBLE;
        }
        if lx == px2 && ly == py2 {
            return DIRT_PEBBLE;
        }
        if lx == px2 + 1 && ly == py2 + 1 {
            return DIRT_DARK;
        }

        match h & 7 {
            0 => DIRT_DARK,
            1 | 2 => DIRT_MID,
            3 => DIRT_PEBBLE,
            _ => DIRT_BASE,
        }
    }

    fn steel_wall(lx: u32, ly: u32) -> Color {
        if lx == 0 || ly == 0 {
            return STEEL_LIGHT;
        }
        if lx == 15 || ly == 15 {
            return STEEL_DARK;
        }
        if lx == 1 || ly == 1 {
            return STEEL_LIGHT;
        }
        if lx == 14 || ly == 14 {
            return STEEL_DARK;
        }

        // Corner rivets at (3,3), (12,3), (3,12), (12,12)
        let rivet_x = lx == 3 || lx == 12;
        let rivet_y = ly == 3 || ly == 12;
        if rivet_x && rivet_y {
            return STEEL_RIVET_HI;
        }
        let rivet_sh_x = lx == 4 || lx == 13;
        let rivet_sh_y = ly == 4 || ly == 13;
        if rivet_sh_x && rivet_sh_y {
            return STEEL_RIVET_LO;
        }

        // Subtle recessed inner plate border
        if (lx == 5 || lx == 10) && (5..=10).contains(&ly)
            || (ly == 5 || ly == 10) && (5..=10).contains(&lx)
        {
            return STEEL_DARK;
        }

        STEEL_MID
    }

    fn brick_wall(lx: u32, ly: u32) -> Color {
        // 4 horizontal brick courses (4px tall each) with staggered vertical mortar
        let course = ly / 4;
        let in_row = ly % 4;
        if in_row == 3 {
            return BRICK_MORTAR;
        }

        let offset = if course % 2 == 0 { 0 } else { 4 };
        let shifted_x = (lx + offset) % 8;
        if shifted_x == 7 {
            return BRICK_MORTAR;
        }
        if in_row == 0 || shifted_x == 0 {
            return BRICK_HI;
        }
        if in_row == 2 && shifted_x == 6 {
            return BRICK_DARK;
        }
        BRICK_MID
    }

    fn boulder(&self, lx: u32, ly: u32) -> Color {
        // Shaded sphere centered at (7.5, 7.5) in half-pixel coordinates (15, 15)
        let dx = (lx as i32) * 2 - 15;
        let dy = (ly as i32) * 2 - 15;
        let r2 = dx * dx + dy * dy;

        if r2 > 14 * 14 {
            return self.noise().cavern_pixel(lx, ly);
        }
        if r2 > 12 * 12 {
            return BOULDER_SHADOW;
        }

        // Specular highlight toward top-left
        let hdx = dx + 5;
        let hdy = dy + 5;
        let hd2 = hdx * hdx + hdy * hdy;
        if hd2 <= 10 {
            return BOULDER_SPEC;
        }
        if hd2 <= 38 {
            return BOULDER_LIGHT;
        }

        // Subtle stone crack line
        if (lx == 9 && (6..=9).contains(&ly)) || (lx == 10 && ly == 9) {
            return BOULDER_SHADOW;
        }

        if dx + dy > 8 {
            BOULDER_DARK
        } else {
            BOULDER_MID
        }
    }

    fn diamond(&self, lx: u32, ly: u32) -> Color {
        let dx = (lx as i32 - 7).abs();
        let dy = (ly as i32 - 7).abs();
        let manhattan = dx + dy;

        if manhattan > 6 {
            // Animated corner sparkle twinkle
            let phase = (self.tick + (self.col as u32) * 3 + (self.row as u32) * 5) % 8;
            if phase == 0 && ((lx == 2 && ly == 2) || (lx == 13 && ly == 13)) {
                return GEM_WHITE;
            }
            if phase == 4 && ((lx == 13 && ly == 2) || (lx == 2 && ly == 13)) {
                return GEM_BRIGHT;
            }
            return self.noise().cavern_pixel(lx, ly);
        }

        if manhattan == 6 {
            return GEM_EDGE;
        }

        let shimmer = ((self.tick + (self.col as u32) + (self.row as u32)) % 6) as i32;
        if dx <= 1 && dy <= 1 {
            return if shimmer < 2 { GEM_WHITE } else { GEM_BRIGHT };
        }

        // Top-left bright facet, bottom-right deep facet
        if (lx as i32) < 8 && (ly as i32) < 8 {
            if shimmer == 3 && manhattan <= 3 {
                GEM_WHITE
            } else {
                GEM_BRIGHT
            }
        } else if (lx as i32) >= 8 && (ly as i32) >= 8 {
            GEM_DEEP
        } else {
            GEM_CYAN
        }
    }

    fn exit_closed(lx: u32, ly: u32) -> Color {
        if lx <= 1 || lx >= 14 || ly <= 1 || ly >= 14 {
            return EXIT_FRAME;
        }
        // Center lock plate
        if (6..=9).contains(&lx) && (6..=9).contains(&ly) {
            return if (7..=8).contains(&lx) && (7..=8).contains(&ly) {
                EXIT_LOCK
            } else {
                STEEL_DARK
            };
        }
        // Vertical iron bars
        if lx == 4 || lx == 7 || lx == 8 || lx == 11 {
            return EXIT_BAR;
        }
        CAVERN_BG
    }

    fn exit_open(&self, lx: u32, ly: u32) -> Color {
        if lx == 0 || lx == 15 || ly == 0 || ly == 15 {
            return EXIT_GOLD;
        }
        if lx == 1 || lx == 14 || ly == 1 || ly == 14 {
            return EXIT_FRAME;
        }
        let dx = (lx as i32) * 2 - 15;
        let dy = (ly as i32) * 2 - 15;
        let dist = ((dx * dx + dy * dy) as u32) / 14;
        let pulse = (dist + self.tick) % 4;
        match pulse {
            0 => EXIT_GLOW,
            1 => EXIT_GOLD,
            2 => GEM_CYAN,
            _ => GEM_DEEP,
        }
    }
}

/// Animated subterranean Badger hero sprite with directional flip and digging paws.
struct BadgerSprite {
    badger: BadgerState,
    tick: u32,
}

impl BadgerSprite {
    const fn new(badger: BadgerState, tick: u32) -> Self {
        Self { badger, tick }
    }

    fn sample(&self, lx: u32, ly: u32) -> Option<Color> {
        // Flip horizontally when facing Left for expressive sprite direction
        let fx = if self.badger.facing() == Direction::Left {
            15 - lx
        } else {
            lx
        };

        // Rounded badger ears at top-left & top-right
        let left_ear = (2..=4).contains(&fx) && (1..=3).contains(&ly);
        let right_ear = (11..=13).contains(&fx) && (1..=3).contains(&ly);
        if left_ear || right_ear {
            if (fx == 3 || fx == 12) && ly == 2 {
                return Some(BADGER_WHITE);
            }
            return Some(BADGER_DARK);
        }

        // Little animated digging paws at bottom
        let step = self.tick & 1;
        let left_paw = (3..=5).contains(&fx) && ly == (14 - step);
        let right_paw = (10..=12).contains(&fx) && ly == (13 + step);
        if left_paw || right_paw {
            return Some(BADGER_PAW);
        }

        // Head/body rounded silhouette
        let dx = (fx as i32) * 2 - 15;
        let dy = (ly as i32) * 2 - 16;
        if dx * dx + dy * dy > 13 * 13 {
            return None;
        }

        // Snout & nose (shifted slightly forward toward right)
        if (8..=10).contains(&fx) && (9..=10).contains(&ly) {
            return Some(BADGER_NOSE);
        }

        // Bright gold eyes inside dark badger stripes
        if (fx == 5 || fx == 10) && ly == 6 {
            return Some(BADGER_EYE);
        }

        // Iconic dark eye stripes flanking the central white blaze
        if ((4..=6).contains(&fx) || (9..=11).contains(&fx)) && (4..=9).contains(&ly) {
            return Some(BADGER_DARK);
        }

        // Central white facial blaze
        if (7..=8).contains(&fx) && (2..=11).contains(&ly) {
            return Some(BADGER_WHITE);
        }

        // White cheeks & grey body fur
        if ly <= 9 {
            Some(BADGER_WHITE)
        } else {
            Some(BADGER_FUR)
        }
    }
}

/// Patrolling cave bug enemy sprite with flapping wings and directional glowing eyes.
struct CaveBugSprite {
    bug: CaveBug,
    tick: u32,
}

impl CaveBugSprite {
    const fn new(bug: CaveBug, tick: u32) -> Self {
        Self { bug, tick }
    }

    fn sample(&self, lx: u32, ly: u32) -> Option<Color> {
        let wing_flap = self.tick & 1;

        // Animated antennae / wings
        if (lx == 4 || lx == 11) && (ly == 1 + wing_flap || ly == 2 + wing_flap) {
            return Some(BUG_WING);
        }
        if (lx == 1 || lx == 14) && ((6 + wing_flap)..=(9 + wing_flap)).contains(&ly) {
            return Some(BUG_WING);
        }

        let dx = (lx as i32) * 2 - 15;
        let dy = (ly as i32) * 2 - 16;
        let r2 = dx * dx + dy * dy;
        if r2 > 11 * 11 {
            return None;
        }

        // Glowing eyes oriented slightly toward facing direction
        let eye_y = match self.bug.dir() {
            Direction::Up => 5,
            Direction::Down => 10,
            Direction::Left | Direction::Right => 7,
        };
        if (lx == 5 || lx == 10) && ly == eye_y {
            return Some(BUG_EYE);
        }

        if r2 > 9 * 9 {
            return Some(BUG_SHELL_DARK);
        }
        if ly <= 6 && (6..=9).contains(&lx) {
            return Some(BUG_SHELL_HI);
        }
        Some(BUG_SHELL)
    }
}

/// Localized status banner overlay for paused, cave-clear, and game-over phases.
struct CaveBanner {
    phase: GamePhase,
    is_de: bool,
}

impl CaveBanner {
    const fn new(phase: GamePhase, is_de: bool) -> Self {
        Self { phase, is_de }
    }

    fn overlay(&self) -> Option<HudOverlay> {
        match self.phase {
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::CaveClear { .. } => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de {
                    "HOEHLE FREI!"
                } else {
                    "CAVE CLEAR!"
                }),
                accent: ACCENT_GOLD,
            }),
            GamePhase::GameOver => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy("GAME OVER"),
                accent: GAME_OVER_RED,
            }),
            GamePhase::Playing => None,
        }
    }
}
