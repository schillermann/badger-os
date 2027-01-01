//! Fast scanline-accelerated 3D pseudo-3D alpine downhill [`MediaSurfaceSource`] surface and
//! declarative [`GameHud`] publisher for [`BadgerAlpineSession`] (`#![no_std]`,
//! `#![forbid(unsafe_code)]`, zero-heap, zero-float).

mod backdrop;
mod props;
mod skier;

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::engine::{BadgerAlpineSession, GamePhase};
use crate::math::{SURFACE_HEIGHT, SURFACE_WIDTH};

use self::backdrop::{AlpineSky, SnowSlope};
use self::props::ScanlineProps;
use self::skier::SkierSprite;

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Alpine (`"BALP"`).
pub const BADGER_ALPINE_SURFACE_ID: u32 = 0x4241_4C50;

/// Focal/height constant mapping scanline `dy = y - horizon_y` to depth `z_q8 = Z_PROJ_NUM / dy`.
/// At `dy = 134` (bottom of screen), `z ≈ 3.1 m`; at `dy = 3` (horizon), `z ≈ 140 m`.
pub(super) const Z_PROJ_NUM: i32 = 108_000;
/// Base horizon Y pixel before hill pitch and jump elevation.
const BASE_HORIZON_Y: i32 = 66;
/// Half screen width (`160 px`).
pub(super) const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;

const OUT_OF_BOUNDS: Color = Color::rgb(0x06, 0x0C, 0x18);

pub(super) const SNOW_LIGHT: Color = Color::rgb(0xF4, 0xF9, 0xFF);
pub(super) const SNOW_SHADOW: Color = Color::rgb(0x8A, 0xA6, 0xCC);
pub(super) const EDGE_RED: Color = Color::rgb(0xE8, 0x2C, 0x38);
pub(super) const EDGE_BLUE: Color = Color::rgb(0x1E, 0x72, 0xE8);

const ACCENT_ICE: Color = Color::rgb(0x38, 0xD8, 0xFF);
pub(super) const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x28);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x40, 0x48);

/// Per-scanline camera and slope geometry shared across prop projection and backdrop sampling.
#[derive(Clone, Copy)]
pub(super) struct ScanlineView {
    pub(super) py: i32,
    pub(super) player_z: i32,
    pub(super) player_x: i32,
    pub(super) horizon_base: i32,
    pub(super) cur_curve: i32,
}

impl MediaSurfaceSource for BadgerAlpineSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        let mut px = [Color::rgb(0, 0, 0)];
        self.sample_row(surface_id, x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != BADGER_ALPINE_SURFACE_ID || y >= SURFACE_HEIGHT {
            for slot in out.iter_mut() {
                *slot = OUT_OF_BOUNDS;
            }
            return;
        }

        let py = y as i32;
        let player_z = self.player_z_q8();
        let player_x = self.player_x_q8();
        let course = self.course();
        let lean = i32::from(self.lean_q8());
        let jump_px = (self.jump_y_q8() >> 5).min(38);
        let horizon_base =
            (BASE_HORIZON_Y + (i32::from(self.camera_pitch_q8()) >> 8) + (jump_px / 3))
                .clamp(38, 96);
        let cur_curve = course.curve_at(self.distance_m() + 20);

        let view = ScanlineView {
            py,
            player_z,
            player_x,
            horizon_base,
            cur_curve,
        };
        let props = ScanlineProps::for_scanline(self.objects(), view);

        let skier_y = 168 - jump_px;
        let tick = self.tick_counter();
        let skier = SkierSprite::new(self, skier_y, tick);
        let skier_row_active = skier.is_active_at(py);
        let sky = AlpineSky::new(course, player_x, cur_curve);
        let slope = SnowSlope::new(self, cur_curve);
        let wind = WindStreaks::new(self.speed_kmh(), tick);

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start.saturating_add(i as u32);
            if x >= SURFACE_WIDTH {
                *slot = OUT_OF_BOUNDS;
                continue;
            }
            let px = x as i32;

            // Subtle camera bank tilt when carving hard left/right.
            let roll = ((px - HALF_W) * lean) >> 13;
            let horiz_y = horizon_base + roll;

            // 1. Foreground Badger skier + snow spray (always closest to camera).
            if skier_row_active {
                if let Some(c) = skier.sample(px, py) {
                    *slot = c;
                    continue;
                }
            }

            // 2. Depth-sorted 3D billboard objects (nearest first).
            if let Some(c) = props.sample(px, py, tick) {
                *slot = c;
                continue;
            }

            // 3. Sky & parallax snow-capped alpine mountains above horizon, or 3D snow slope below.
            let color = if py < horiz_y {
                sky.sample(px, py, horiz_y)
            } else {
                slope.sample(px, py, horiz_y)
            };

            // 4. High-speed alpine wind streaks near screen edges (> 105 km/h).
            *slot = wind.apply(color, px, py);
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_ALPINE_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let banner = AlpineBanner::new(self.phase(), self.language() == LanguageTag::DE);
        Some(match banner.overlay() {
            Some(overlay) => hud.with_overlay(overlay),
            None => hud,
        })
    }
}

/// High-speed peripheral wind streaks overlaid near the screen edges above 105 km/h.
struct WindStreaks {
    speed_kmh: u16,
    tick: u32,
}

impl WindStreaks {
    const fn new(speed_kmh: u16, tick: u32) -> Self {
        Self { speed_kmh, tick }
    }

    fn apply(&self, color: Color, px: i32, py: i32) -> Color {
        if self.speed_kmh >= 105 && (px < 36 || px > SURFACE_WIDTH as i32 - 36) {
            let streak_hash = ((py * 17 + (self.tick as i32) * 7) ^ (px * 13)) & 63;
            if streak_hash == 0 {
                return color.lerp(Color::rgb(0xFF, 0xFF, 0xFF), 2, 3);
            }
        }
        color
    }
}

/// Localized status banner overlay for paused, finished, and wipeout phases.
struct AlpineBanner {
    phase: GamePhase,
    is_de: bool,
}

impl AlpineBanner {
    const fn new(phase: GamePhase, is_de: bool) -> Self {
        Self { phase, is_de }
    }

    fn overlay(&self) -> Option<HudOverlay> {
        match self.phase {
            GamePhase::Paused => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_ICE,
            }),
            GamePhase::Finished => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "ZIEL!" } else { "FINISH!" }),
                accent: ACCENT_GOLD,
            }),
            GamePhase::GameOver => Some(HudOverlay::Banner {
                title: HudText::from_str_lossy(if self.is_de { "STURZ!" } else { "WIPEOUT" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => None,
        }
    }
}
