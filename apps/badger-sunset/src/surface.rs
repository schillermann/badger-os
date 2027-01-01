//! Scanline-accelerated Super-Scaler 3D coastal sunset [`MediaSurfaceSource`] and [`GameHud`]
//! surface for **Badger Sunset** (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_compositor::{Color, GameHud, MediaSurfaceSource};

use crate::engine::{BadgerSunsetSession, DriverState, MAX_PLAYERS};
use crate::math::{SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::sprites::{PlayerRoadster, ScanlineBillboards};
use crate::stage::{BiomeKind, BiomePalette, StageNode, ROAD_HALF_WIDTH_Q8};
use crate::viewport::{SessionHud, SplitscreenLayout, Viewport, ViewportHud};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Sunset (`"BSUN"`).
pub const BADGER_SUNSET_SURFACE_ID: u32 = 0x4253_554E;

/// Perspective projection constant mapping scanline `dy = y - horizon_y` to `z_q8 = Z_PROJ_NUM / dy`.
pub(crate) const Z_PROJ_NUM: i32 = 112_000;
/// Base horizon scanline before rolling hill pitch modulation.
const BASE_HORIZON_Y: i32 = 76;
/// Half screen width (`160 px`).
pub(crate) const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;

pub(crate) const ACCENT_SUNSET: Color = Color::rgb(0xFF, 0x9C, 0x38);
pub(crate) const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x3A);
pub(crate) const ACCENT_RED: Color = Color::rgb(0xFF, 0x44, 0x48);
pub(crate) const ACCENT_CYAN: Color = Color::rgb(0x38, 0xE8, 0xFF);
pub(crate) const ACCENT_PINK: Color = Color::rgb(0xFF, 0x38, 0x8C);
const ACCENT_VIOLET: Color = Color::rgb(0xC8, 0x64, 0xFF);
pub(crate) const DIVIDER_COLOR: Color = Color::rgb(0x16, 0x0E, 0x28);
pub(crate) const DIVIDER_GLOW: Color = Color::rgb(0x68, 0x24, 0x68);

/// Signature 80s convertible paint schemes `(body, sunlit_highlight, badge_accent)` for P1..P4.
pub(crate) const PLAYER_PALETTES: [(Color, Color, Color); MAX_PLAYERS] = [
    (
        Color::rgb(0xD8, 0x1E, 0x2E), // P1 Cherry Red
        Color::rgb(0xFF, 0x52, 0x56),
        ACCENT_RED,
    ),
    (
        Color::rgb(0x18, 0xA8, 0xE8), // P2 Electric Cyan
        Color::rgb(0x5E, 0xEC, 0xFF),
        ACCENT_CYAN,
    ),
    (
        Color::rgb(0xE8, 0xA4, 0x18), // P3 Solar Gold
        Color::rgb(0xFF, 0xDC, 0x58),
        ACCENT_GOLD,
    ),
    (
        Color::rgb(0xA8, 0x38, 0xE8), // P4 Neon Violet
        Color::rgb(0xDC, 0x7E, 0xFF),
        ACCENT_VIOLET,
    ),
];

impl MediaSurfaceSource for BadgerSunsetSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        let mut px = [Color::rgb(0, 0, 0)];
        self.sample_row(surface_id, x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != BADGER_SUNSET_SURFACE_ID || y >= SURFACE_HEIGHT {
            for slot in out.iter_mut() {
                *slot = Color::rgb(0x10, 0x08, 0x20);
            }
            return;
        }

        let layout = SplitscreenLayout::for_players(self.human_player_count());
        if !layout.is_split() {
            ViewportScanline::new(self, Viewport::full(), false).write_into(x_start, y, out);
            return;
        }

        // Fill splitscreen divider bars first.
        let (is_h_divider, fill) = SplitscreenLayout::divider_fill(y);
        for slot in out.iter_mut() {
            *slot = fill;
        }
        if is_h_divider {
            return;
        }

        for &vp in layout.viewports() {
            if vp.contains_y(y) {
                ViewportScanline::new(self, vp, true).write_into(x_start, y, out);
            }
        }

        // In 3-player mode, draw a retro synthwave standings panel in the 4th quadrant.
        if let Some(quadrant) = layout.standings_quadrant() {
            if quadrant.contains_y(y) {
                quadrant.write_row(self, x_start, y, out);
            }
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_SUNSET_SURFACE_ID {
            return None;
        }
        Some(SessionHud::new(self).build())
    }
}

/// Scanline compositor for a single player's [`Viewport`] row.
#[derive(Clone, Copy)]
struct ViewportScanline<'a> {
    session: &'a BadgerSunsetSession,
    viewport: Viewport,
    show_hud: bool,
}

impl<'a> ViewportScanline<'a> {
    const fn new(session: &'a BadgerSunsetSession, viewport: Viewport, show_hud: bool) -> Self {
        Self {
            session,
            viewport,
            show_hud,
        }
    }

    fn write_into(&self, x_start: u32, y: u32, out: &mut [Color]) {
        let Some((clip_x0, clip_x1)) = self.viewport.clip_x(x_start, out.len()) else {
            return;
        };

        let ly = y - self.viewport.y0();
        let py = self.viewport.virtual_y(ly);

        let slot = self.viewport.player_slot();
        let driver = self.session.driver(slot);
        let stage = self.session.stage();
        let biome = stage.biome();
        let pal = biome.palette();
        let cur_curve = stage.curve_at(driver.distance_m() + 18);
        let horizon_y = (BASE_HORIZON_Y + (i32::from(driver.camera_pitch_q8()) >> 8)).clamp(52, 98);
        let sky_scroll = driver.sky_scroll_q8() >> 7;
        let tick = self.session.tick_counter();

        let billboards = ScanlineBillboards::project(self.session, slot, py, horizon_y, cur_curve);
        let sky = SunsetSky::new(biome, &pal, horizon_y, sky_scroll, tick);
        let road = HighwayScanline::at_scanline(stage, &pal, driver, py, horizon_y, cur_curve);

        let in_car_band = py >= 152;
        let car_cx = HALF_W + (i32::from(driver.steer_lean_q8()) >> 5);
        let roadster = PlayerRoadster::new(driver, slot, tick, car_cx);
        let speed_lines = driver.speed_kmh() >= 255 && py >= 18;
        let rank = if self.show_hud {
            self.session.player_rank(slot)
        } else {
            1
        };
        let hud = ViewportHud::new(slot, rank, driver, self.viewport.width());

        for x in clip_x0..clip_x1 {
            let out_idx = (x - x_start) as usize;
            let lx = x - self.viewport.x0();
            let px = self.viewport.virtual_x(lx);

            // 1. Sky / OutRun Sun / Parallax Horizon OR Pseudo-3D Highway
            let mut color = match road {
                Some(highway) => highway.sample(px),
                None => sky.sample(px, py),
            };

            // 2. Depth-sorted 3D roadside billboards, NPC traffic & rival roadsters
            color = billboards.composite_at(px, py, tick, color);

            // 3. Player Badger Roadster convertible (color-coded per slot)
            if in_car_band {
                if let Some(car_px) = roadster.sample(px, py) {
                    color = car_px;
                }
            }

            // 4. Subtle high-speed wind streaks at >255 km/h
            if speed_lines && !(26..=294).contains(&px) {
                let h = ((px * 13 + py * 7 + (tick as i32) * 19) & 63) == 0;
                if h {
                    color = color.lerp(Color::rgb(0xFF, 0xFA, 0xE8), 2, 3);
                }
            }

            // 5. Compact splitscreen per-viewport HUD badge (P1..P4, rank, speed, gear)
            if self.show_hud && ly < 11 {
                if let Some(hud_px) = hud.sample(lx, ly) {
                    color = hud_px;
                }
            }

            out[out_idx] = color;
        }
    }
}

/// Coastal sunset sky gradient, twilight stars, striped OutRun sun, and two-layer parallax horizon.
#[derive(Clone, Copy)]
struct SunsetSky<'a> {
    biome: BiomeKind,
    pal: &'a BiomePalette,
    horizon_y: i32,
    sky_scroll: i32,
    tick: u32,
}

impl<'a> SunsetSky<'a> {
    const fn new(
        biome: BiomeKind,
        pal: &'a BiomePalette,
        horizon_y: i32,
        sky_scroll: i32,
        tick: u32,
    ) -> Self {
        Self {
            biome,
            pal,
            horizon_y,
            sky_scroll,
            tick,
        }
    }

    fn sample(&self, px: i32, py: i32) -> Color {
        // 1. Vertical 3-stop sky gradient
        let h = self.horizon_y.max(1);
        let mid_y = h / 2;
        let mut color = if py < mid_y {
            self.pal
                .sky_top
                .lerp(self.pal.sky_mid, py as u32, mid_y.max(1) as u32)
        } else {
            self.pal.sky_mid.lerp(
                self.pal.sky_bot,
                (py - mid_y) as u32,
                (h - mid_y).max(1) as u32,
            )
        };

        // 2. Twinkling twilight stars in night/dusk biomes
        if self.pal.has_stars && py < h - 14 {
            let star_hash = ((px.wrapping_mul(37) ^ py.wrapping_mul(91)) + (px >> 3)) & 127;
            if star_hash == 0 {
                let twinkle = ((self.tick as i32 + px + py) & 15) > 4;
                if twinkle {
                    color = Color::rgb(0xF6, 0xFA, 0xFF);
                }
            }
        }

        // 3. Iconic striped OutRun sunset sun!
        let sun_cx = 160 - (self.sky_scroll / 4).rem_euclid(320) + 160;
        let sun_x = sun_cx.rem_euclid(320);
        let sun_cy = self.horizon_y - 22;
        let sdx = px - sun_x;
        let sdy = py - sun_cy;
        let dist_sq = sdx * sdx + sdy * sdy;
        const SUN_R: i32 = 22;
        if dist_sq <= SUN_R * SUN_R {
            // Horizontal OutRun scanline cutouts across the lower half of the sun disc.
            let in_stripe_gap = sdy > 2 && ((sdy % 5) == 0 || (sdy > 11 && (sdy % 5) == 1));
            if !in_stripe_gap {
                let t = ((sdy + SUN_R) as u32).min((SUN_R * 2) as u32);
                color = self
                    .pal
                    .sun_top
                    .lerp(self.pal.sun_bot, t, (SUN_R * 2) as u32);
            }
        } else if dist_sq <= (SUN_R + 7) * (SUN_R + 7) {
            // Soft sunset halo around the sun
            color = color.lerp(self.pal.sun_bot, 1, 4);
        }

        // 4. Two-layer parallax horizon silhouette
        let sx_far = (px + (self.sky_scroll / 2)).rem_euclid(160);
        let sx_near = (px + self.sky_scroll).rem_euclid(128);

        match self.biome {
            BiomeKind::NeonNight => {
                // Synthwave city skyline with glowing cyan/magenta windows!
                let bldg_idx = sx_near / 16;
                let bldg_h = match bldg_idx & 7 {
                    0 => 22,
                    1 => 34,
                    2 => 18,
                    3 => 40,
                    4 => 26,
                    5 => 32,
                    6 => 16,
                    _ => 28,
                };
                if py >= self.horizon_y - bldg_h {
                    color = self.pal.horizon_near;
                    let local_x = sx_near % 16;
                    let local_y = self.horizon_y - py;
                    if (3..=12).contains(&local_x) && (local_x % 3) == 0 && (local_y % 4) == 2 {
                        color = if (bldg_idx & 1) == 0 {
                            ACCENT_CYAN
                        } else {
                            ACCENT_PINK
                        };
                    }
                }
            }
            BiomeKind::Coast | BiomeKind::Palms => {
                // Distant coastal ridge + shimmering ocean strip right above the road horizon
                let ridge_h = 14 - (sx_far - 80).abs() / 6;
                if py >= self.horizon_y - ridge_h.max(3) - 6 && py < self.horizon_y - 6 {
                    color = self.pal.horizon_far;
                }
                if py >= self.horizon_y - 6 {
                    // Ocean water with sparkling sun reflection!
                    let shimmer = ((px - sun_x).abs() < 26 + (self.horizon_y - py) * 2)
                        && (((px + (self.tick as i32) * 2 + py * 5) & 7) == 0);
                    color = if shimmer {
                        self.pal.sun_top
                    } else {
                        self.pal.horizon_near
                    };
                }
            }
            BiomeKind::Canyon | BiomeKind::Volcanic => {
                // Stepped desert mesas / jagged volcanic cliffs
                let mesa_h = if (20..=66).contains(&sx_far) {
                    22
                } else if (95..=140).contains(&sx_far) {
                    16
                } else {
                    8
                };
                if py >= self.horizon_y - mesa_h {
                    color = self.pal.horizon_far;
                }
                let near_h = 12 - (sx_near - 64).abs() / 7;
                if py >= self.horizon_y - near_h.max(3) {
                    color = self.pal.horizon_near;
                }
            }
            BiomeKind::Valley | BiomeKind::AlpinePass => {
                // Twin layered mountain ranges
                let far_h = 24 - (sx_far - 80).abs() / 4;
                if py >= self.horizon_y - far_h.max(4) {
                    color = self.pal.horizon_far;
                }
                let near_h = 15 - (sx_near - 64).abs() / 5;
                if py >= self.horizon_y - near_h.max(3) {
                    color = self.pal.horizon_near;
                }
            }
        }

        color
    }
}

/// Precomputed perspective highway geometry and stripes for a single scanline below the horizon.
#[derive(Clone, Copy)]
struct HighwayScanline<'a> {
    pal: &'a BiomePalette,
    center_x: i32,
    half_px: i32,
    fork_gap_px: i32,
    stripe_alt: bool,
    curb_alt: bool,
    dash_on: bool,
}

impl<'a> HighwayScanline<'a> {
    fn at_scanline(
        stage: StageNode,
        pal: &'a BiomePalette,
        driver: &DriverState,
        py: i32,
        horizon_y: i32,
        cur_curve: i32,
    ) -> Option<Self> {
        if py < horizon_y {
            return None;
        }
        let dy = (py - horizon_y).max(1);
        let z_q8 = Z_PROJ_NUM / dy;
        let z_m = z_q8 >> 8;
        let world_m = driver.distance_m() + z_m;
        let curve_shift = (cur_curve * z_m * z_m) >> 13;
        let center_x = HALF_W - ((driver.x_q8() * dy) / 256) + curve_shift;
        let half_px = ((ROAD_HALF_WIDTH_Q8 * dy) / 256).max(6);
        let fork_gap_q8 = stage.fork_gap_q8(world_m);
        let fork_gap_px = (fork_gap_q8 * dy) / 256;
        let stripe_alt = ((world_m >> 3) & 1) == 0;
        let curb_alt = ((world_m >> 2) & 1) == 0;
        let dash_on = (world_m % 16) < 7;
        Some(Self {
            pal,
            center_x,
            half_px,
            fork_gap_px,
            stripe_alt,
            curb_alt,
            dash_on,
        })
    }

    fn sample(&self, px: i32) -> Color {
        let dx = (px - self.center_x).abs();
        let curb_w = (self.half_px / 9).max(2);

        // Fork split zone: two diverging highways separated by a striped median island!
        if self.fork_gap_px > 2 {
            let outer_road = self.half_px + self.fork_gap_px;
            if dx < self.fork_gap_px {
                // Central fork median island (alternating chevron warning stripes)
                if dx >= self.fork_gap_px - curb_w {
                    return if self.curb_alt {
                        self.pal.curb_a
                    } else {
                        self.pal.curb_b
                    };
                }
                return if self.stripe_alt {
                    self.pal.ground_light
                } else {
                    self.pal.ground_dark
                };
            }
            if dx <= outer_road {
                let local = dx - self.fork_gap_px;
                // Dashed lane line down the center of each branch road
                if self.dash_on && (local - self.half_px / 2).abs() <= (self.half_px / 28).max(1) {
                    return self.pal.lane_mark;
                }
                return if self.stripe_alt {
                    self.pal.road_light
                } else {
                    self.pal.road_dark
                };
            }
            if dx <= outer_road + curb_w {
                return if self.curb_alt {
                    self.pal.curb_a
                } else {
                    self.pal.curb_b
                };
            }
            return if self.stripe_alt {
                self.pal.ground_light
            } else {
                self.pal.ground_dark
            };
        }

        // Standard 3-lane highway
        if dx <= self.half_px {
            // Two dashed lane dividers splitting the highway into 3 lanes
            let lane_div = self.half_px / 3;
            let line_half_w = (self.half_px / 36).max(1);
            if self.dash_on && (dx - lane_div).abs() <= line_half_w {
                return self.pal.lane_mark;
            }
            return if self.stripe_alt {
                self.pal.road_light
            } else {
                self.pal.road_dark
            };
        }
        if dx <= self.half_px + curb_w {
            return if self.curb_alt {
                self.pal.curb_a
            } else {
                self.pal.curb_b
            };
        }
        if self.stripe_alt {
            self.pal.ground_light
        } else {
            self.pal.ground_dark
        }
    }
}
