//! Zero-framebuffer-RAM procedural SNES-style 2D renderer ([`MediaSurfaceSource`]) for
//! [`BomberBadgerSession`].

use badger_compositor::{
    Color, GameHud, HudChampionBanner, HudFigureColors, HudMatchSetup, HudMetric, HudOverlay,
    HudPlayerRow, HudPlayerStandings, HudSetupOption, HudText, MediaSurfaceSource, HUD_LABEL,
    HUD_VALUE, MAX_HUD_PLAYERS,
};

use crate::arena::{
    GridPos, PowerUpKind, Tile, SUB_SCALE, SURFACE_HEIGHT, SURFACE_WIDTH, TILE_SIZE,
};
use crate::engine::{BomberBadgerSession, GamePhase, ROUND_DURATION_MS, WINNER_SLIDE_MS};
use crate::entity::{Bomb, CellEffect, ControllerKind, Flame, FlameKind, Player, PlayerLife};
use crate::ui::BomberBadgerStrings;

/// Stable capability-gated [`badger_compositor::UiNode::MediaSurface`] ID (`"BOMB"`).
pub const BOMBER_BADGER_SURFACE_ID: u32 = 0x424F_4D42;
/// Secondary right-sidebar [`badger_compositor::UiNode::MediaSurface`] ID (`"BORS"`) showing all
/// 4 players with their Bomber Badger figures and win counters on Desktop.
pub const BOMBER_ROSTER_SURFACE_ID: u32 = 0x424F_5253;
/// Logical width of the Desktop right-sidebar player figure roster surface.
pub const ROSTER_SURFACE_WIDTH: u32 = 160;
/// Logical height of the Desktop right-sidebar player figure roster surface (4 × 26 px).
pub const ROSTER_SURFACE_HEIGHT: u32 = 104;

const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x4A);
const PIP_GOLD_BORDER: Color = Color::rgb(0xC8, 0x84, 0x10);
const ROSTER_BG: Color = Color::rgb(0x0E, 0x14, 0x28);
const ROSTER_ROW_HI: Color = Color::rgb(0x1C, 0x2A, 0x52);
const ROSTER_BORDER: Color = Color::rgb(0x2A, 0x44, 0x88);
const PIP_EMPTY: Color = Color::rgb(0x28, 0x34, 0x54);

// --- Classic SNES Bomber Badger Color Palette ---
const GRASS_LIGHT: Color = Color::rgb(0x46, 0xA8, 0x48);
const GRASS_DARK: Color = Color::rgb(0x3B, 0x96, 0x3D);
const GRASS_SHADOW: Color = Color::rgb(0x28, 0x6C, 0x2B);

const BORDER_BASE: Color = Color::rgb(0x52, 0x64, 0x7A);
const BORDER_LIGHT: Color = Color::rgb(0x88, 0x9C, 0xB4);
const BORDER_DARK: Color = Color::rgb(0x2E, 0x3A, 0x4A);

const PILLAR_FACE: Color = Color::rgb(0x98, 0xA2, 0xAE);
const PILLAR_TOP: Color = Color::rgb(0xCE, 0xD6, 0xE0);
const PILLAR_SHADOW: Color = Color::rgb(0x52, 0x5B, 0x66);
const PILLAR_RIVET: Color = Color::rgb(0x3D, 0x45, 0x4E);

const BRICK_FACE: Color = Color::rgb(0xC8, 0x74, 0x3C);
const BRICK_LIGHT: Color = Color::rgb(0xE6, 0x9A, 0x5E);
const BRICK_DARK: Color = Color::rgb(0x8E, 0x4A, 0x22);
const BRICK_MORTAR: Color = Color::rgb(0x5A, 0x32, 0x1A);

const BOMB_BODY: Color = Color::rgb(0x1E, 0x24, 0x34);
const BOMB_SHINE: Color = Color::rgb(0x82, 0x94, 0xB4);
const BOMB_OUTLINE: Color = Color::rgb(0x0C, 0x10, 0x18);
const FUSE_CORD: Color = Color::rgb(0xD2, 0xA4, 0x5C);
const SPARK_BRIGHT: Color = Color::rgb(0xFF, 0xF0, 0x66);
const SPARK_HOT: Color = Color::rgb(0xFF, 0x55, 0x22);

const FLAME_CORE: Color = Color::rgb(0xFF, 0xFC, 0xC4);
const FLAME_MID: Color = Color::rgb(0xFF, 0xB8, 0x24);
const FLAME_OUTER: Color = Color::rgb(0xE8, 0x3B, 0x18);

const ITEM_BG_BOMB: Color = Color::rgb(0x2A, 0x78, 0xD4);
const ITEM_BG_FIRE: Color = Color::rgb(0xD8, 0x46, 0x24);
const ITEM_BG_SPEED: Color = Color::rgb(0x2C, 0xA8, 0x64);
const ITEM_FRAME: Color = Color::rgb(0xF8, 0xE8, 0x68);

/// 4-player classic SNES Bomber Badger outfit colors `(helmet, body, accent)`.
const PLAYER_PALETTES: [(Color, Color, Color); 4] = [
    // P1: White Bomber Badger (classic blue suit + pink boots/antenna)
    (
        Color::rgb(0xF6, 0xF8, 0xFC),
        Color::rgb(0x32, 0x6C, 0xD8),
        Color::rgb(0xF0, 0x58, 0x94),
    ),
    // P2: Black Bomber Badger (charcoal helmet + yellow/gold visor & boots)
    (
        Color::rgb(0x2A, 0x2E, 0x38),
        Color::rgb(0x46, 0x4C, 0x5E),
        Color::rgb(0xF4, 0xC4, 0x28),
    ),
    // P3: Red Bomber Badger (crimson helmet + white/gold accents)
    (
        Color::rgb(0xE0, 0x32, 0x32),
        Color::rgb(0xA8, 0x1E, 0x24),
        Color::rgb(0xFF, 0xD8, 0x4A),
    ),
    // P4: Blue/Cyan Bomber Badger (cobalt helmet + cyan accents)
    (
        Color::rgb(0x26, 0x94, 0xE8),
        Color::rgb(0x1C, 0x5C, 0xB0),
        Color::rgb(0x70, 0xF0, 0xFF),
    ),
];

/// Computes the horizontal center pixel `x` of the giant match-winner figure as it slides
/// smoothly from the right edge (`SURFACE_WIDTH + 44`) into the center (`SURFACE_WIDTH / 2`).
#[must_use]
pub(crate) const fn winner_figure_center_x(anim_ms: u32) -> i32 {
    let target_x = (SURFACE_WIDTH / 2) as i32;
    let start_x = (SURFACE_WIDTH as i32) + 44;
    let t = if anim_ms >= WINNER_SLIDE_MS {
        WINNER_SLIDE_MS
    } else {
        anim_ms
    };
    let inv = (WINNER_SLIDE_MS - t) as i32;
    let span = WINNER_SLIDE_MS as i32;
    let rem_dx = ((start_x - target_x) * inv * inv) / (span * span);
    target_x + rem_dx
}

impl MediaSurfaceSource for BomberBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id == BOMBER_ROSTER_SURFACE_ID {
            return sample_roster_surface(self, x, y);
        }
        if surface_id != BOMBER_BADGER_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return BORDER_DARK;
        }

        // Match-Over celebration: large winning Bomber Badger figure slides in from the right to
        // the exact center over a dimmed arena backdrop.
        if let GamePhase::MatchOver { winner, anim_ms } = self.phase() {
            if let Some(color) =
                sample_match_winner(winner, anim_ms, x as i32, y as i32, self.ticks())
            {
                return color;
            }
            let bg = self.sample_arena_pixel(x, y);
            return Color::rgb(bg.red() / 3, bg.green() / 3, bg.blue() / 3);
        }

        self.sample_arena_pixel(x, y)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id == BOMBER_BADGER_SURFACE_ID {
            Some(build_game_hud(self))
        } else {
            None
        }
    }
}

impl BomberBadgerSession {
    fn sample_arena_pixel(&self, x: u32, y: u32) -> Color {
        // Top-border SNES round countdown bar (embedded in top border wall so timer updates
        // smoothly via `TickEffect::MediaOnly` with zero 1-Hz full-viewport HiDPI repaints).
        if (6..=12).contains(&y) && (22..SURFACE_WIDTH - 22).contains(&x) {
            return sample_timer_bar(x, y, self.round_ms_left());
        }

        let col = (x / TILE_SIZE) as u8;
        let row = (y / TILE_SIZE) as u8;
        let lx = x % TILE_SIZE;
        let ly = y % TILE_SIZE;
        let tile_pos = GridPos::new(col, row);

        // 1. Active players (front-most layer, checked by pixel proximity to each player's sub-tile center).
        let px = x as i32;
        let py = y as i32;
        for player in self.players() {
            if let Some(color) = sample_player(player, px, py, self.ticks()) {
                return color;
            }
        }

        // 2. O(1) dynamic per-tile overlay (flame, bomb, or crumbling soft block).
        match self.effect_at(tile_pos) {
            CellEffect::Empty => {}
            CellEffect::Flame(flame) => {
                if let Some(color) = sample_flame(&flame, lx, ly, self.ticks()) {
                    return color;
                }
            }
            CellEffect::Bomb(bomb) => {
                if let Some(color) = sample_bomb(&bomb, lx, ly, self.ticks()) {
                    return color;
                }
            }
            CellEffect::Crumble(crumble) => {
                if let Some(color) = sample_crumble(lx, ly, crumble.remaining_ms()) {
                    return color;
                }
            }
        }

        // 3. Revealed power-up item on floor.
        if let Some(item) = self.map().item(tile_pos) {
            if let Some(color) = sample_powerup(item, lx, ly, self.ticks()) {
                return color;
            }
        }

        // 4. Base terrain tile (border, hard pillar, soft brick, or emerald grass with cast shadow).
        match self.map().tile(tile_pos) {
            Tile::BorderWall => sample_border(lx, ly),
            Tile::HardPillar => sample_pillar(lx, ly),
            Tile::SoftBlock => sample_brick(lx, ly),
            Tile::Floor => {
                let has_wall_above = row > 0
                    && matches!(
                        self.map().tile(GridPos::new(col, row - 1)),
                        Tile::BorderWall | Tile::HardPillar | Tile::SoftBlock
                    );
                sample_grass(col, row, lx, ly, has_wall_above)
            }
        }
    }
}

fn is_player_highlighted(session: &BomberBadgerSession, idx: usize) -> bool {
    match session.phase() {
        GamePhase::MatchOver { winner, .. } => usize::from(winner) == idx,
        _ => {
            let max_wins = session
                .players()
                .iter()
                .map(|p| p.stats().wins())
                .max()
                .unwrap_or(0);
            max_wins > 0 && session.players()[idx].stats().wins() == max_wins
        }
    }
}

fn build_game_hud(session: &BomberBadgerSession) -> GameHud {
    let strings = BomberBadgerStrings::for_language(session.language());

    let design_metric = HudMetric::new(
        HudText::from_str_lossy(strings.modal.design_label),
        HudText::from_str_lossy(strings.design_name(session.arena_design())),
        HUD_LABEL,
        HUD_VALUE,
    );
    let goal_metric = HudMetric::new(
        HudText::from_str_lossy(strings.modal.max_wins_label),
        HudText::from_args(format_args!("{}", session.target_wins())),
        ACCENT_GOLD,
        ACCENT_GOLD,
    );

    let hud = GameHud::empty()
        .with_metric(design_metric)
        .with_metric(goal_metric)
        .with_player_standings(build_player_standings(session, strings));

    match build_phase_overlay(session, strings) {
        Some(overlay) => hud.with_overlay(overlay),
        None => hud,
    }
}

fn build_player_standings(
    session: &BomberBadgerSession,
    strings: BomberBadgerStrings,
) -> HudPlayerStandings {
    let in_setup = matches!(session.phase(), GamePhase::Setup { .. });
    let mut rows = [None; MAX_HUD_PLAYERS];
    for (idx, player) in session.players().iter().enumerate() {
        let label = match player.controller() {
            ControllerKind::Gamepad(pad) => {
                HudText::from_args(format_args!("P{} PAD{}", idx + 1, pad + 1))
            }
            ControllerKind::Keyboard => {
                HudText::from_args(format_args!("P{} {}", idx + 1, strings.roster.key_tag))
            }
            ControllerKind::Cpu => {
                HudText::from_args(format_args!("P{} {}", idx + 1, strings.roster.cpu_tag))
            }
        };
        let (helmet, body, accent) = PLAYER_PALETTES[idx % 4];
        rows[idx] = Some(HudPlayerRow::new(
            label,
            player.stats().wins(),
            HudFigureColors::new(helmet, body, accent),
            player.is_alive() || in_setup,
            is_player_highlighted(session, idx),
        ));
    }

    HudPlayerStandings::new(
        HudText::from_str_lossy(strings.roster.players_title),
        session.target_wins(),
        rows,
        ACCENT_GOLD,
    )
}

fn build_phase_overlay(
    session: &BomberBadgerSession,
    strings: BomberBadgerStrings,
) -> Option<HudOverlay> {
    match session.phase() {
        GamePhase::Setup { .. } => Some(HudOverlay::MatchSetup(HudMatchSetup::new(
            HudText::from_str_lossy(strings.status.setup_title),
            [
                HudSetupOption::new(
                    HudText::from_str_lossy(strings.modal.design_label),
                    HudText::from_str_lossy(strings.design_name(session.arena_design())),
                ),
                HudSetupOption::new(
                    HudText::from_str_lossy(strings.modal.max_wins_label),
                    HudText::from_args(format_args!("{}", session.target_wins())),
                ),
            ],
            HudText::from_str_lossy(strings.modal.setup_hint),
            session.setup_focus(),
            ACCENT_GOLD,
        ))),
        GamePhase::Paused => Some(HudOverlay::Banner {
            title: HudText::from_str_lossy(strings.status.paused),
            accent: ACCENT_GOLD,
        }),
        GamePhase::RoundOver { winner: None } => Some(HudOverlay::Banner {
            title: HudText::from_str_lossy(strings.status.draw),
            accent: ACCENT_GOLD,
        }),
        GamePhase::RoundOver { winner: Some(id) } => Some(HudOverlay::Banner {
            title: HudText::from_args(format_args!("P{} {}", id + 1, strings.status.wins_suffix)),
            accent: PLAYER_PALETTES[usize::from(id) % 4].2,
        }),
        GamePhase::MatchOver { winner, .. } => {
            let wins = session.players()[usize::from(winner) % 4].stats().wins();
            Some(HudOverlay::Champion(HudChampionBanner::new(
                HudText::from_args(format_args!(
                    "P{} {}",
                    winner + 1,
                    strings.modal.champion_suffix
                )),
                HudText::from_args(format_args!("{}/{}", wins, session.target_wins())),
                HudText::from_str_lossy(strings.modal.new_match_hint),
                ACCENT_GOLD,
            )))
        }
        GamePhase::Playing => None,
    }
}

/// Renders the giant match-winner Bomber Badger figure (4× scale) sliding in from the right edge
/// into the exact center and celebrating with a victory hop.
fn sample_match_winner(winner_id: u8, anim_ms: u32, px: i32, py: i32, ticks: u32) -> Option<Color> {
    const SCALE: i32 = 4;
    let cx = winner_figure_center_x(anim_ms);
    let arrived = anim_ms >= WINNER_SLIDE_MS;
    let hop = if arrived {
        match (ticks / 4) % 8 {
            1 | 5 => -4,
            2 | 4 => -8,
            3 => -10,
            _ => 0,
        }
    } else if (ticks / 3) & 1 == 0 {
        -2
    } else {
        0
    };
    let cy = (SURFACE_HEIGHT as i32) / 2 + 12 + hop;
    let stride = if !arrived {
        if (ticks / 3) & 1 == 0 {
            1
        } else {
            -1
        }
    } else if hop < -4 {
        1
    } else {
        0
    };
    let sx = (px - cx).div_euclid(SCALE);
    let sy = (py - cy).div_euclid(SCALE);
    sample_bomber_sprite(
        PLAYER_PALETTES[usize::from(winner_id) % 4],
        sx,
        sy,
        stride,
        true,
    )
}

/// Renders the Desktop right-sidebar player figure roster (`BOMBER_ROSTER_SURFACE_ID`, 160×104):
/// all 4 players stacked vertically with their Bomber Badger figure, color stripe, and win pips.
fn sample_roster_surface(session: &BomberBadgerSession, x: u32, y: u32) -> Color {
    if x >= ROSTER_SURFACE_WIDTH || y >= ROSTER_SURFACE_HEIGHT {
        return ROSTER_BG;
    }
    if x == 0 || y == 0 || x == ROSTER_SURFACE_WIDTH - 1 || y == ROSTER_SURFACE_HEIGHT - 1 {
        return ROSTER_BORDER;
    }

    let row_h = ROSTER_SURFACE_HEIGHT / 4; // 26 px per player
    let idx = ((y / row_h) as usize).min(3);
    let ly = y % row_h;
    if ly == row_h - 1 && idx < 3 {
        return ROSTER_BORDER;
    }

    let player = &session.players()[idx];
    let wins = player.stats().wins();
    let target = session.target_wins();
    let highlighted = is_player_highlighted(session, idx);

    // Left accent stripe in player's accent color.
    if (2..=4).contains(&x) && (3..row_h - 3).contains(&ly) {
        return PLAYER_PALETTES[idx].2;
    }

    // Bomber Badger figure sprite centered at (18, 13) inside the 26px row.
    let fx = (x as i32) - 18;
    let fy = (ly as i32) - 13;
    let alive = player.is_alive() || matches!(session.phase(), GamePhase::Setup { .. });
    if let Some(color) = sample_bomber_sprite(PLAYER_PALETTES[idx], fx, fy, 0, alive) {
        return color;
    }

    // Win pips (up to `target` boxes, filled in gold for each win achieved).
    let pip_x0 = 34u32;
    let pip_y0 = 8u32;
    let pip_size = 10u32;
    let pip_step = 13u32;
    if (pip_y0..pip_y0 + pip_size).contains(&ly) && x >= pip_x0 {
        let rel = x - pip_x0;
        let pip_idx = (rel / pip_step) as u8;
        let in_pip_x = rel % pip_step;
        if pip_idx < target && in_pip_x < pip_size {
            let filled = pip_idx < wins;
            let border = in_pip_x == 0
                || in_pip_x == pip_size - 1
                || ly == pip_y0
                || ly == pip_y0 + pip_size - 1;
            return if filled {
                if border {
                    PIP_GOLD_BORDER
                } else {
                    ACCENT_GOLD
                }
            } else if border {
                ROSTER_BORDER
            } else {
                PIP_EMPTY
            };
        }
    }

    if highlighted {
        ROSTER_ROW_HI
    } else {
        ROSTER_BG
    }
}

fn sample_bomber_sprite(
    palette: (Color, Color, Color),
    dx: i32,
    dy: i32,
    stride: i32,
    alive: bool,
) -> Option<Color> {
    if dx.abs() > 8 || dy.abs() > 9 {
        return None;
    }
    let dim = |c: Color| -> Color {
        if alive {
            c
        } else {
            Color::rgb(c.red() / 2, c.green() / 2, c.blue() / 2)
        }
    };
    let helmet = dim(palette.0);
    let body = dim(palette.1);
    let accent = dim(palette.2);
    let outline = Color::rgb(0x14, 0x16, 0x1E);
    let skin = dim(Color::rgb(0xFD, 0xD2, 0xA8));

    // Antenna bobble on top of classic Bomber Badger helmet
    if (dx - stride).abs() <= 1 && (-9..=-7).contains(&dy) {
        return Some(accent);
    }

    // Round helmet (`dy` in `-6..=0`)
    let head_dy = dy + 3;
    let head_r2 = dx * dx + head_dy * head_dy;
    if dy <= 0 && head_r2 <= 25 {
        // Visor / face window with classic two vertical black eyes
        if (-4..=-1).contains(&dy) && dx.abs() <= 3 {
            if (dx == -2 || dx == 2) && (dy == -3 || dy == -2) {
                return Some(outline);
            }
            return Some(skin);
        }
        if head_r2 >= 18 {
            return Some(outline);
        }
        return Some(helmet);
    }

    // Torso / tunic (`dy` in `1..=5`)
    if (1..=5).contains(&dy) && dx.abs() <= 4 {
        if dx.abs() == 4 {
            return Some(outline);
        }
        // Belt buckle accent
        if dy == 4 {
            return Some(if dx.abs() <= 1 { accent } else { outline });
        }
        return Some(body);
    }

    // Animated boots (`dy` in `6..=8`)
    if (6..=8).contains(&dy) {
        let left_foot = (-4..=-1).contains(&dx) && dy <= 7 + stride.max(0);
        let right_foot = (1..=4).contains(&dx) && dy <= 7 + (-stride).max(0);
        if left_foot || right_foot {
            return Some(accent);
        }
    }

    None
}

fn sample_timer_bar(x: u32, y: u32, round_ms_left: u32) -> Color {
    let left = 22;
    let right = SURFACE_WIDTH - 23;
    if y == 6 || y == 12 || x == left || x == right {
        return BORDER_DARK;
    }
    let inner_w = right - left - 1;
    let filled =
        ((u64::from(round_ms_left) * u64::from(inner_w)) / u64::from(ROUND_DURATION_MS)) as u32;
    let rel_x = x - left - 1;
    if rel_x < filled {
        if round_ms_left > 45_000 {
            Color::rgb(0x4E, 0xD8, 0x64)
        } else if round_ms_left > 20_000 {
            FLAME_MID
        } else {
            FLAME_OUTER
        }
    } else {
        Color::rgb(0x1E, 0x26, 0x30)
    }
}

fn sample_grass(col: u8, row: u8, lx: u32, ly: u32, cast_shadow: bool) -> Color {
    if cast_shadow && ly < 3 {
        return GRASS_SHADOW;
    }
    let checker = (col ^ row) & 1 == 0;
    let base = if checker { GRASS_LIGHT } else { GRASS_DARK };
    // Subtle SNES turf speckle
    if (lx == 4 && ly == 6) || (lx == 14 && ly == 13) {
        return if checker { GRASS_DARK } else { GRASS_LIGHT };
    }
    base
}

fn sample_border(lx: u32, ly: u32) -> Color {
    if lx < 2 || ly < 2 {
        BORDER_LIGHT
    } else if lx >= TILE_SIZE - 2
        || ly >= TILE_SIZE - 2
        || ((lx == 5 || lx == 14) && (ly == 5 || ly == 14))
    {
        BORDER_DARK
    } else {
        BORDER_BASE
    }
}

fn sample_pillar(lx: u32, ly: u32) -> Color {
    if lx == 0 || ly == 0 || lx == TILE_SIZE - 1 || ly == TILE_SIZE - 1 {
        return PILLAR_RIVET;
    }
    if lx <= 2 || ly <= 2 {
        return PILLAR_TOP;
    }
    if lx >= TILE_SIZE - 3 || ly >= TILE_SIZE - 3 {
        return PILLAR_SHADOW;
    }
    if (lx == 5 || lx == 14) && (ly == 5 || ly == 14) {
        return PILLAR_RIVET;
    }
    PILLAR_FACE
}

fn sample_brick(lx: u32, ly: u32) -> Color {
    // Classic 3-course staggered terracotta brick wall
    let mortar_h = ly == 0 || ly == 6 || ly == 13 || ly == 19;
    let course = if ly < 6 {
        0
    } else if ly < 13 {
        1
    } else {
        2
    };
    let mortar_v = if course == 1 {
        lx == 0 || lx == 10 || lx == 19
    } else {
        lx == 5 || lx == 15
    };
    if mortar_h || mortar_v {
        return BRICK_MORTAR;
    }
    if ly == 1 || ly == 7 || ly == 14 {
        return BRICK_LIGHT;
    }
    if ly == 5 || ly == 12 || ly == 18 {
        return BRICK_DARK;
    }
    BRICK_FACE
}

fn sample_crumble(lx: u32, ly: u32, remaining_ms: u16) -> Option<Color> {
    let phase = (remaining_ms / 110) as u32;
    let hash = (lx.wrapping_mul(7) ^ ly.wrapping_mul(13) ^ phase.wrapping_mul(5)) & 7;
    if hash <= phase + 1 {
        Some(if hash & 1 == 0 {
            BRICK_LIGHT
        } else {
            BRICK_DARK
        })
    } else {
        None
    }
}

fn sample_powerup(kind: PowerUpKind, lx: u32, ly: u32, ticks: u32) -> Option<Color> {
    if !(2..TILE_SIZE - 2).contains(&lx) || !(2..TILE_SIZE - 2).contains(&ly) {
        return None;
    }
    // Animated pulsing golden frame
    if lx == 2 || lx == TILE_SIZE - 3 || ly == 2 || ly == TILE_SIZE - 3 {
        return Some(if (ticks / 4) & 1 == 0 {
            ITEM_FRAME
        } else {
            Color::rgb(0xFF, 0xFF, 0xFF)
        });
    }
    let dx = (lx as i32) - 10;
    let dy = (ly as i32) - 10;
    match kind {
        PowerUpKind::BombUp => {
            if dx * dx + dy * dy <= 16 {
                Some(if dx < 0 && dy < 0 {
                    BOMB_SHINE
                } else {
                    BOMB_BODY
                })
            } else if dx == 2 && dy == -5 {
                Some(SPARK_BRIGHT)
            } else {
                Some(ITEM_BG_BOMB)
            }
        }
        PowerUpKind::FireUp => {
            if dx.abs() + dy.abs() <= 4 || ((0..=4).contains(&dy) && dx.abs() <= 3) {
                Some(if dx.abs() <= 1 && (-1..=2).contains(&dy) {
                    FLAME_CORE
                } else {
                    FLAME_MID
                })
            } else {
                Some(ITEM_BG_FIRE)
            }
        }
        PowerUpKind::SpeedUp => {
            // Classic lightning bolt / winged boot silhouette
            let bolt = (dy <= 0 && (-1..=2).contains(&dx))
                || (dy > 0 && dy <= 4 && (-2..=1).contains(&dx))
                || (dy == 0 && dx.abs() <= 3);
            if bolt {
                Some(SPARK_BRIGHT)
            } else {
                Some(ITEM_BG_SPEED)
            }
        }
    }
}

fn sample_bomb(bomb: &Bomb, lx: u32, ly: u32, ticks: u32) -> Option<Color> {
    // Pulse faster as fuse nears detonation
    let pulse_period = if bomb.fuse_ms() < 700 { 2 } else { 5 };
    let pulse = ((ticks / pulse_period) & 1) as i32;
    let dx = (lx as i32) - 10;
    let dy = (ly as i32) - 11;
    let r = 6 + pulse;
    let dist_sq = dx * dx + dy * dy;

    // Sparking fuse on top
    if (1..=3).contains(&dx) && (-9..=-6).contains(&dy) {
        return Some(if (ticks & 1) == 0 && dx >= 2 && dy <= -7 {
            SPARK_BRIGHT
        } else if dx >= 2 && dy <= -7 {
            SPARK_HOT
        } else {
            FUSE_CORD
        });
    }

    if dist_sq <= r * r {
        if dist_sq >= (r - 1) * (r - 1) {
            return Some(BOMB_OUTLINE);
        }
        if dx <= -2 && dy <= -2 && dist_sq <= (r - 2) * (r - 2) {
            return Some(BOMB_SHINE);
        }
        if bomb.fuse_ms() < 600 && (ticks & 1) == 0 {
            return Some(FLAME_OUTER);
        }
        return Some(BOMB_BODY);
    }
    None
}

fn sample_flame(flame: &Flame, lx: u32, ly: u32, ticks: u32) -> Option<Color> {
    let cx = (lx as i32) - 10;
    let cy = (ly as i32) - 10;
    let shrink = if flame.remaining_ms() < 140 { 2 } else { 0 };
    let width = (7 - shrink).max(3);
    let flicker = (ticks & 1) as i32;

    let inside = match flame.kind() {
        FlameKind::Center => cx.abs() <= width || cy.abs() <= width,
        FlameKind::Horizontal => cy.abs() <= width - flicker,
        FlameKind::Vertical => cx.abs() <= width - flicker,
        FlameKind::TipUp => cx.abs() <= width - flicker && cy >= -width,
        FlameKind::TipDown => cx.abs() <= width - flicker && cy <= width,
        FlameKind::TipLeft => cy.abs() <= width - flicker && cx >= -width,
        FlameKind::TipRight => cy.abs() <= width - flicker && cx <= width,
    };
    if !inside {
        return None;
    }

    let core = match flame.kind() {
        FlameKind::Center => cx.abs() <= 3 && cy.abs() <= 3,
        FlameKind::Horizontal | FlameKind::TipLeft | FlameKind::TipRight => cy.abs() <= 2,
        FlameKind::Vertical | FlameKind::TipUp | FlameKind::TipDown => cx.abs() <= 2,
    };
    let mid = match flame.kind() {
        FlameKind::Center => cx.abs() <= 5 || cy.abs() <= 5,
        FlameKind::Horizontal | FlameKind::TipLeft | FlameKind::TipRight => cy.abs() <= 4,
        FlameKind::Vertical | FlameKind::TipUp | FlameKind::TipDown => cx.abs() <= 4,
    };

    Some(if core {
        FLAME_CORE
    } else if mid {
        FLAME_MID
    } else {
        FLAME_OUTER
    })
}

fn sample_player(player: &Player, px: i32, py: i32, ticks: u32) -> Option<Color> {
    match player.life() {
        PlayerLife::Dead => return None,
        PlayerLife::Dying { .. } if (ticks & 1) == 0 => return None,
        _ => {}
    }

    let center_x = (player.pos().x * (TILE_SIZE as i32)) / SUB_SCALE;
    let center_y = (player.pos().y * (TILE_SIZE as i32)) / SUB_SCALE;
    let dx = px - center_x;
    let dy = py - center_y;
    let stride = if player.is_moving() {
        if (player.walk_phase() / 3) & 1 == 0 {
            1
        } else {
            -1
        }
    } else {
        0
    };
    sample_bomber_sprite(
        PLAYER_PALETTES[(player.id() as usize) % 4],
        dx,
        dy,
        stride,
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winner_figure_slides_monotonically_from_right_to_center() {
        let center_x = (SURFACE_WIDTH / 2) as i32;
        let x_start = winner_figure_center_x(0);
        let x_mid = winner_figure_center_x(WINNER_SLIDE_MS / 2);
        let x_end = winner_figure_center_x(WINNER_SLIDE_MS);
        let x_after = winner_figure_center_x(WINNER_SLIDE_MS + 500);
        assert!(x_start > SURFACE_WIDTH as i32);
        assert!(x_start > x_mid && x_mid > center_x);
        assert_eq!(x_end, center_x);
        assert_eq!(x_after, center_x);
    }
}
