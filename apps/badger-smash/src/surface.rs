//! Zero-allocation procedural [`MediaSurfaceSource`] surface and declarative [`GameHud`]
//! publisher for [`BadgerSmashSession`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::court::{
    fp_to_px, COURT_BOTTOM, COURT_CENTER_Y, COURT_LEFT, COURT_RIGHT, COURT_TOP, DISC_RADIUS_PX,
    FIVE_PT_BOTTOM, FIVE_PT_TOP, NET_X, SURFACE_HEIGHT, SURFACE_WIDTH,
};
use crate::engine::{Athlete, BadgerSmashSession, DiscState, GamePhase, WallSpark};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Smash (`"BSMS"`).
pub const BADGER_SMASH_SURFACE_ID: u32 = 0x4253_4D53;

// Retro-arcade synth court palette.
const RAIL_OUTER: Color = Color::rgb(0x0B, 0x10, 0x22);
const RAIL_BODY: Color = Color::rgb(0x16, 0x24, 0x44);
const RAIL_NEON: Color = Color::rgb(0x28, 0xE6, 0xFF);
const RAIL_NEON_GLOW: Color = Color::rgb(0x14, 0x6A, 0x8A);

const COURT_TURF_A: Color = Color::rgb(0x0B, 0x2E, 0x44);
const COURT_TURF_B: Color = Color::rgb(0x0E, 0x38, 0x52);
const COURT_LINE: Color = Color::rgb(0x22, 0x6A, 0x8C);
const NET_WHITE: Color = Color::rgb(0xE8, 0xF8, 0xFF);
const NET_GLOW: Color = Color::rgb(0x46, 0xB8, 0xDC);

const GOAL_3PT_A: Color = Color::rgb(0xF6, 0xC8, 0x1E);
const GOAL_3PT_B: Color = Color::rgb(0xB8, 0x82, 0x12);
const GOAL_5PT_A: Color = Color::rgb(0xFF, 0x38, 0x4E);
const GOAL_5PT_B: Color = Color::rgb(0xFF, 0xB8, 0x22);
const GOAL_DIVIDER: Color = Color::rgb(0xFF, 0xF4, 0xC8);

const DISC_CORE: Color = Color::rgb(0xFF, 0xFF, 0xFF);
const DISC_CYAN_RIM: Color = Color::rgb(0x28, 0xE8, 0xFF);
const DISC_CYAN_HALO: Color = Color::rgb(0x14, 0x88, 0xB8);
const DISC_SUPER_RIM: Color = Color::rgb(0xFF, 0x9E, 0x1A);
const DISC_SUPER_HALO: Color = Color::rgb(0xFF, 0x4E, 0x1A);

const TRAIL_CYAN_NEAR: Color = Color::rgb(0x24, 0xC4, 0xE6);
const TRAIL_CYAN_FAR: Color = Color::rgb(0x12, 0x6A, 0x8E);
const TRAIL_GOLD_NEAR: Color = Color::rgb(0xFF, 0xB8, 0x22);
const TRAIL_GOLD_FAR: Color = Color::rgb(0xB8, 0x4A, 0x14);

const BADGER_FUR_LIGHT: Color = Color::rgb(0xEC, 0xF0, 0xF8);
const BADGER_FUR_DARK: Color = Color::rgb(0x1E, 0x24, 0x32);
const BADGER_NOSE: Color = Color::rgb(0x10, 0x14, 0x1E);
const BADGER_EYE: Color = Color::rgb(0xFF, 0xD8, 0x2E);

const P1_JERSEY: Color = Color::rgb(0x12, 0x7A, 0xD8);
const P1_HEADBAND: Color = Color::rgb(0x28, 0xE6, 0xFF);
const P1_AFTERIMAGE: Color = Color::rgb(0x1A, 0x74, 0x9A);

const P2_JERSEY: Color = Color::rgb(0xC8, 0x24, 0x3C);
const P2_HEADBAND: Color = Color::rgb(0xFF, 0xC8, 0x28);
const P2_AFTERIMAGE: Color = Color::rgb(0x8E, 0x2C, 0x44);

const SMASH_AURA: Color = Color::rgb(0xFF, 0xD4, 0x26);
const SPARK_BRIGHT: Color = Color::rgb(0xFF, 0xFA, 0xD6);
const SPARK_GOLD: Color = Color::rgb(0xFF, 0xAE, 0x22);

const ACCENT_CYAN: Color = Color::rgb(0x28, 0xE6, 0xFF);
const ACCENT_CRIMSON: Color = Color::rgb(0xFF, 0x48, 0x62);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x24);

impl MediaSurfaceSource for BadgerSmashSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        if surface_id != BADGER_SMASH_SURFACE_ID || x >= SURFACE_WIDTH || y >= SURFACE_HEIGHT {
            return RAIL_OUTER;
        }

        let px = x as i32;
        let py = y as i32;

        // 1. Top-most layer: neon wall-bounce spark.
        if let Some(spark) = self.spark() {
            if let Some(c) = ImpactSpark::new(spark).sample(px, py) {
                return c;
            }
        }

        // 2. Flying energy disc (front layer).
        let disc = EnergyDisc::new(self.disc());
        if let Some(c) = disc.sample(px, py) {
            return c;
        }

        // 3. Glowing disc comet trail.
        if let Some(c) = disc.sample_trail(px, py) {
            return c;
        }

        // 4. Stylized Badger athletes (and dash afterimages).
        let players = self.players();
        if let Some(c) = AthleteSprite::new(players[0], true).sample(px, py) {
            return c;
        }
        if let Some(c) = AthleteSprite::new(players[1], false).sample(px, py) {
            return c;
        }

        // 5. Top and bottom neon bounce rails.
        if !(COURT_TOP..COURT_BOTTOM).contains(&py) {
            return NeonRail.sample(px, py);
        }

        // 6. Left and right 3-PT / 5-PT goal walls.
        if !(COURT_LEFT..COURT_RIGHT).contains(&px) {
            return GoalWall::new(self.frame_counter()).sample(px, py);
        }

        // 7. Synth-arcade court floor, lines, and glowing center net.
        CourtFloor.sample(px, py)
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_SMASH_SURFACE_ID {
            return None;
        }

        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let banner = MatchBanner::new(
            self.phase(),
            self.is_two_player(),
            self.language() == LanguageTag::DE,
        );
        Some(match banner.overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        })
    }
}

/// Neon starburst spark flashed when the disc ricochets off a rail.
struct ImpactSpark {
    spark: WallSpark,
}

impl ImpactSpark {
    const fn new(spark: WallSpark) -> Self {
        Self { spark }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        let dx = (px - i32::from(self.spark.x)).abs();
        let dy = (py - i32::from(self.spark.y)).abs();
        if dx <= 2 && dy <= 2 {
            return Some(SPARK_BRIGHT);
        }
        if (dx == 0 && dy <= 6) || (dy == 0 && dx <= 6) || (dx == dy && dx <= 4) {
            return Some(SPARK_GOLD);
        }
        None
    }
}

/// Flying arena energy disc and its receding glowing comet trail.
struct EnergyDisc<'a> {
    disc: &'a DiscState,
}

impl<'a> EnergyDisc<'a> {
    const fn new(disc: &'a DiscState) -> Self {
        Self { disc }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        let cx = fp_to_px(self.disc.x_fp);
        let cy = fp_to_px(self.disc.y_fp);
        let dx = px - cx;
        let dy = py - cy;
        let d2 = dx * dx + dy * dy;

        let core_r2 = (DISC_RADIUS_PX - 2) * (DISC_RADIUS_PX - 2);
        let rim_r2 = DISC_RADIUS_PX * DISC_RADIUS_PX;
        let halo_r2 = (DISC_RADIUS_PX + 2) * (DISC_RADIUS_PX + 2);

        if d2 <= core_r2 {
            Some(DISC_CORE)
        } else if d2 <= rim_r2 {
            Some(if self.disc.is_super {
                DISC_SUPER_RIM
            } else {
                DISC_CYAN_RIM
            })
        } else if d2 <= halo_r2 {
            Some(if self.disc.is_super {
                DISC_SUPER_HALO
            } else {
                DISC_CYAN_HALO
            })
        } else {
            None
        }
    }

    fn sample_trail(&self, px: i32, py: i32) -> Option<Color> {
        let count = self.disc.trail_count as usize;
        for i in 0..count {
            let (tx, ty) = self.disc.trail[i];
            let dx = px - i32::from(tx);
            let dy = py - i32::from(ty);
            let r = (DISC_RADIUS_PX - (i as i32 / 2)).max(1);
            if dx * dx + dy * dy <= r * r {
                return Some(match (self.disc.is_super, i < 3) {
                    (true, true) => TRAIL_GOLD_NEAR,
                    (true, false) => TRAIL_GOLD_FAR,
                    (false, true) => TRAIL_CYAN_NEAR,
                    (false, false) => TRAIL_CYAN_FAR,
                });
            }
        }
        None
    }
}

/// Stylized Badger athlete sprite including power-smash aura, hit flash, and dash afterimage.
struct AthleteSprite {
    athlete: Athlete,
    is_p1: bool,
}

impl AthleteSprite {
    const fn new(athlete: Athlete, is_p1: bool) -> Self {
        Self { athlete, is_p1 }
    }

    fn sample(&self, px: i32, py: i32) -> Option<Color> {
        let cx = fp_to_px(self.athlete.x_fp);
        let cy = fp_to_px(self.athlete.y_fp);

        if let Some(c) = self.sample_body(px - cx, py - cy) {
            return Some(c);
        }

        // Dash afterimage rendered behind the athlete while dashing.
        if self.athlete.dash_active_ms > 0 {
            let ax = fp_to_px(self.athlete.prev_x_fp);
            let ay = fp_to_px(self.athlete.prev_y_fp);
            let dx = px - ax;
            let dy = py - ay;
            if dx * dx + dy * dy <= 64 && ((px + py) & 1) == 0 {
                return Some(if self.is_p1 {
                    P1_AFTERIMAGE
                } else {
                    P2_AFTERIMAGE
                });
            }
        }

        None
    }

    fn sample_body(&self, dx: i32, dy: i32) -> Option<Color> {
        let d2 = dx * dx + dy * dy;

        // Power Smash readiness aura ring.
        if self.athlete.smash_window_ms > 0 && (90..=132).contains(&d2) {
            return Some(SMASH_AURA);
        }

        // Brief white impact flash on paddle hit.
        if self.athlete.hit_flash_ms > 0 && d2 <= 81 {
            return Some(DISC_CORE);
        }

        // Cute rounded badger ears at the top corners.
        let left_ear = (dx + 5) * (dx + 5) + (dy + 7) * (dy + 7) <= 7;
        let right_ear = (dx - 5) * (dx - 5) + (dy + 7) * (dy + 7) <= 7;
        if left_ear || right_ear {
            let inner = (dx + 5) * (dx + 5) + (dy + 7) * (dy + 7) <= 2
                || (dx - 5) * (dx - 5) + (dy + 7) * (dy + 7) <= 2;
            return Some(if inner {
                BADGER_FUR_LIGHT
            } else {
                BADGER_FUR_DARK
            });
        }

        // Athletic jersey shoulders at bottom half.
        if (3..=9).contains(&dy) && dx.abs() <= 8 {
            let jersey = if self.is_p1 { P1_JERSEY } else { P2_JERSEY };
            let trim = if self.is_p1 { P1_HEADBAND } else { P2_HEADBAND };
            return Some(if dy == 3 || dx.abs() == 8 {
                trim
            } else {
                jersey
            });
        }

        // Main circular badger head.
        if d2 > 64 {
            return None;
        }

        // Team headband across forehead.
        if (-5..=-4).contains(&dy) && dx.abs() <= 6 {
            return Some(if self.is_p1 { P1_HEADBAND } else { P2_HEADBAND });
        }

        // Snout / nose facing opponent.
        let facing = if self.is_p1 { 1 } else { -1 };
        if (dx - facing * 2).abs() <= 1 && (2..=4).contains(&dy) {
            return Some(BADGER_NOSE);
        }

        // Bright eyes.
        if (dx == -3 || dx == 3) && (-1..=0).contains(&dy) {
            return Some(BADGER_EYE);
        }

        // Classic dark badger vertical face stripes.
        if (2..=5).contains(&dx.abs()) && (-3..=3).contains(&dy) {
            return Some(BADGER_FUR_DARK);
        }

        Some(BADGER_FUR_LIGHT)
    }
}

/// Top and bottom glowing neon arena bounce rails.
struct NeonRail;

impl NeonRail {
    fn sample(&self, px: i32, py: i32) -> Color {
        let dist_from_court = if py < COURT_TOP {
            COURT_TOP - 1 - py
        } else {
            py - COURT_BOTTOM
        };
        if dist_from_court == 0 {
            RAIL_NEON
        } else if dist_from_court == 1 {
            RAIL_NEON_GLOW
        } else if dist_from_court == 2 || ((px / 16) % 2 == 0 && dist_from_court <= 5) {
            RAIL_BODY
        } else {
            RAIL_OUTER
        }
    }
}

/// Left and right animated 3-PT / 5-PT striped goal walls.
struct GoalWall {
    frame: u32,
}

impl GoalWall {
    const fn new(frame: u32) -> Self {
        Self { frame }
    }

    fn sample(&self, px: i32, py: i32) -> Color {
        // Crisp divider lines between 3-PT and 5-PT zones.
        if py == FIVE_PT_TOP || py == FIVE_PT_BOTTOM - 1 {
            return GOAL_DIVIDER;
        }
        let stripe = ((px + py + (self.frame / 4) as i32) >> 2) & 1;
        if (FIVE_PT_TOP..FIVE_PT_BOTTOM).contains(&py) {
            if stripe == 0 {
                GOAL_5PT_A
            } else {
                GOAL_5PT_B
            }
        } else if stripe == 0 {
            GOAL_3PT_A
        } else {
            GOAL_3PT_B
        }
    }
}

/// Synth-arcade court floor with turf stripes, service lines, center circle, and glowing net.
struct CourtFloor;

impl CourtFloor {
    fn sample(&self, px: i32, py: i32) -> Color {
        // Glowing dashed center net.
        if (px - NET_X).abs() <= 1 && (py / 6) % 2 == 0 {
            return if px == NET_X { NET_WHITE } else { NET_GLOW };
        }

        // Center court ring.
        let cdx = px - NET_X;
        let cdy = py - COURT_CENTER_Y;
        let cd2 = cdx * cdx + cdy * cdy;
        if (625..=729).contains(&cd2) {
            return COURT_LINE;
        }

        // Half-court service lines and horizontal mid-line.
        if px == COURT_LEFT + 52 || px == COURT_RIGHT - 52 || py == COURT_CENTER_Y {
            return COURT_LINE;
        }

        // Subtle alternating synth court turf stripes.
        if ((px - COURT_LEFT) / 24) % 2 == 0 {
            COURT_TURF_A
        } else {
            COURT_TURF_B
        }
    }
}

/// Localized match status banner overlay for paused, goal, and match-over phases.
struct MatchBanner {
    phase: GamePhase,
    two_player: bool,
    is_de: bool,
}

impl MatchBanner {
    const fn new(phase: GamePhase, two_player: bool, is_de: bool) -> Self {
        Self {
            phase,
            two_player,
            is_de,
        }
    }

    fn overlay(&self) -> Option<HudOverlay> {
        match self.phase {
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::Goal { scorer, points, .. } => {
                let accent = if points >= 5 {
                    ACCENT_GOLD
                } else if scorer == 0 {
                    ACCENT_CYAN
                } else {
                    ACCENT_CRIMSON
                };
                Some(HudOverlay::Banner {
                    title: self.goal_title(scorer, points),
                    accent,
                })
            }
            GamePhase::MatchOver { winner } => Some(HudOverlay::Banner {
                title: self.winner_title(winner),
                accent: ACCENT_GOLD,
            }),
            GamePhase::Serve { .. } | GamePhase::Playing => None,
        }
    }

    fn goal_title(&self, scorer: u8, points: u8) -> HudText {
        let text = match (scorer, points >= 5, self.two_player, self.is_de) {
            (0, true, _, true) => "P1 +5 PKT!",
            (0, true, _, false) => "P1 +5 PTS!",
            (0, false, _, true) => "P1 +3 PKT!",
            (0, false, _, false) => "P1 +3 PTS!",
            (_, true, true, true) => "P2 +5 PKT!",
            (_, true, true, false) => "P2 +5 PTS!",
            (_, false, true, true) => "P2 +3 PKT!",
            (_, false, true, false) => "P2 +3 PTS!",
            (_, true, false, true) => "CPU +5 PKT!",
            (_, true, false, false) => "CPU +5 PTS!",
            (_, false, false, true) => "CPU +3 PKT!",
            (_, false, false, false) => "CPU +3 PTS!",
        };
        HudText::from_str_lossy(text)
    }

    fn winner_title(&self, winner: u8) -> HudText {
        let text = match (winner, self.two_player, self.is_de) {
            (0, _, true) => "P1 SIEGT!",
            (0, _, false) => "P1 WINS!",
            (_, true, true) => "P2 SIEGT!",
            (_, true, false) => "P2 WINS!",
            (_, false, true) => "CPU SIEGT!",
            (_, false, false) => "CPU WINS!",
        };
        HudText::from_str_lossy(text)
    }
}
