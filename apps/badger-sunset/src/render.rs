//! Fast scanline-accelerated Super-Scaler 3D coastal sunset renderer implementing
//! [`MediaSurfaceSource`] and [`GameHud`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap,
//! zero-float).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::engine::{BadgerSunsetSession, DriverState, GamePhase, MAX_PLAYERS};
use crate::math::{Q8_ONE, SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::stage::{
    BiomeKind, BiomePalette, CarKind, PropKind, DRAW_DISTANCE_M, MAX_PROPS, MAX_TRAFFIC,
    ROAD_HALF_WIDTH_Q8,
};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Sunset (`"BSUN"`).
pub const BADGER_SUNSET_SURFACE_ID: u32 = 0x4253_554E;

/// Perspective projection constant mapping scanline `dy = y - horizon_y` to `z_q8 = Z_PROJ_NUM / dy`.
const Z_PROJ_NUM: i32 = 112_000;
/// Base horizon scanline before rolling hill pitch modulation.
const BASE_HORIZON_Y: i32 = 76;
/// Half screen width (`160 px`).
const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;
/// Maximum combined projected billboards (props + traffic + rival players) evaluated on a single scanline.
const MAX_SCANLINE_OBJS: usize = MAX_PROPS + MAX_TRAFFIC + MAX_PLAYERS;

const ACCENT_SUNSET: Color = Color::rgb(0xFF, 0x9C, 0x38);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD8, 0x3A);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x44, 0x48);
const ACCENT_CYAN: Color = Color::rgb(0x38, 0xE8, 0xFF);
const ACCENT_PINK: Color = Color::rgb(0xFF, 0x38, 0x8C);
const ACCENT_VIOLET: Color = Color::rgb(0xC8, 0x64, 0xFF);
const DIVIDER_COLOR: Color = Color::rgb(0x16, 0x0E, 0x28);
const DIVIDER_GLOW: Color = Color::rgb(0x68, 0x24, 0x68);

/// Signature 80s convertible paint schemes `(body, sunlit_highlight, badge_accent)` for P1..P4.
const PLAYER_PALETTES: [(Color, Color, Color); MAX_PLAYERS] = [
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

const TRAFFIC_COLORS: [Color; 5] = [
    Color::rgb(0x34, 0xB8, 0xFF), // Electric cyan coupe
    Color::rgb(0xFF, 0xD4, 0x38), // Canary yellow sports car
    Color::rgb(0xF0, 0xF2, 0xF8), // Pearl white cruiser
    Color::rgb(0x3A, 0xD8, 0x74), // Mint green compact
    Color::rgb(0xB8, 0x52, 0xF4), // Synth violet coupe
];

#[derive(Clone, Copy)]
struct Viewport {
    player_slot: usize,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
}

#[derive(Clone, Copy)]
enum BillboardKind {
    Prop(PropKind),
    Car(CarKind),
    RivalRoadster,
}

#[derive(Clone, Copy)]
struct ProjectedBillboard {
    kind: BillboardKind,
    sx: i32,
    sy: i32,
    scale_q8: i32,
    half_w_px: i32,
    variant: u8,
    rel_z_q8: i32,
}

impl ProjectedBillboard {
    const EMPTY: Self = Self {
        kind: BillboardKind::Prop(PropKind::Empty),
        sx: 0,
        sy: 0,
        scale_q8: 0,
        half_w_px: 0,
        variant: 0,
        rel_z_q8: 0,
    };
}

fn compute_viewports(human_count: u8) -> ([Viewport; MAX_PLAYERS], usize) {
    let full = Viewport {
        player_slot: 0,
        x0: 0,
        y0: 0,
        w: SURFACE_WIDTH,
        h: SURFACE_HEIGHT,
    };
    let mut list = [full; MAX_PLAYERS];
    match human_count {
        0 | 1 => (list, 1),
        2 => {
            let half_h = (SURFACE_HEIGHT - 2) / 2; // 99
            list[0] = Viewport {
                player_slot: 0,
                x0: 0,
                y0: 0,
                w: SURFACE_WIDTH,
                h: half_h,
            };
            list[1] = Viewport {
                player_slot: 1,
                x0: 0,
                y0: half_h + 2,
                w: SURFACE_WIDTH,
                h: half_h,
            };
            (list, 2)
        }
        _ => {
            let half_w = (SURFACE_WIDTH - 2) / 2; // 159
            let half_h = (SURFACE_HEIGHT - 2) / 2; // 99
            let count = usize::from(human_count.min(MAX_PLAYERS as u8));
            list[0] = Viewport {
                player_slot: 0,
                x0: 0,
                y0: 0,
                w: half_w,
                h: half_h,
            };
            list[1] = Viewport {
                player_slot: 1,
                x0: half_w + 2,
                y0: 0,
                w: half_w,
                h: half_h,
            };
            list[2] = Viewport {
                player_slot: 2,
                x0: 0,
                y0: half_h + 2,
                w: half_w,
                h: half_h,
            };
            list[3] = Viewport {
                player_slot: 3,
                x0: half_w + 2,
                y0: half_h + 2,
                w: half_w,
                h: half_h,
            };
            (list, count)
        }
    }
}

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

        let human_count = self.human_player_count();
        if human_count <= 1 {
            let vp = Viewport {
                player_slot: 0,
                x0: 0,
                y0: 0,
                w: SURFACE_WIDTH,
                h: SURFACE_HEIGHT,
            };
            render_viewport_row(self, vp, false, x_start, y, out);
            return;
        }

        // Fill splitscreen divider bars first.
        let half_h = (SURFACE_HEIGHT - 2) / 2;
        let is_h_divider = y == half_h || y == half_h + 1;
        let fill = if y == half_h {
            DIVIDER_GLOW
        } else {
            DIVIDER_COLOR
        };
        for slot in out.iter_mut() {
            *slot = fill;
        }
        if is_h_divider {
            return;
        }

        let (vps, vp_count) = compute_viewports(human_count);
        for vp in vps.iter().take(vp_count) {
            if y >= vp.y0 && y < vp.y0 + vp.h {
                render_viewport_row(self, *vp, true, x_start, y, out);
            }
        }

        // In 3-player mode, draw a retro synthwave standings panel in the 4th quadrant.
        if human_count == 3 {
            let half_w = (SURFACE_WIDTH - 2) / 2;
            let qx0 = half_w + 2;
            let qy0 = half_h + 2;
            if y >= qy0 {
                render_standings_quadrant(self, qx0, qy0, half_w, half_h, x_start, y, out);
            }
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_SUNSET_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let is_de = self.language() == LanguageTag::DE;
        Some(match self.phase() {
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_CYAN,
            }),
            GamePhase::Finished => {
                if self.human_player_count() > 1 {
                    let winner = usize::from(self.winner_slot().unwrap_or(0)).min(MAX_PLAYERS - 1);
                    let title = HudText::from_args(format_args!(
                        "P{} {}!",
                        winner + 1,
                        if is_de { "SIEGT" } else { "WINS" }
                    ));
                    hud.with_overlay(HudOverlay::Banner {
                        title,
                        accent: PLAYER_PALETTES[winner].2,
                    })
                } else {
                    let title = HudText::from_args(format_args!(
                        "{} {}!",
                        if is_de { "ZIEL" } else { "GOAL" },
                        self.stage().goal_letter()
                    ));
                    hud.with_overlay(HudOverlay::Banner {
                        title,
                        accent: ACCENT_GOLD,
                    })
                }
            }
            GamePhase::GameOver => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "ZEIT UM!" } else { "TIME UP!" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => {
                if self.checkpoint_flash() > 0 {
                    hud.with_overlay(HudOverlay::Banner {
                        title: HudText::from_str_lossy(if is_de {
                            "ZEITBONUS!"
                        } else {
                            "EXTEND TIME!"
                        }),
                        accent: ACCENT_SUNSET,
                    })
                } else {
                    hud
                }
            }
        })
    }
}

fn render_viewport_row(
    session: &BadgerSunsetSession,
    vp: Viewport,
    show_vp_hud: bool,
    x_start: u32,
    y: u32,
    out: &mut [Color],
) {
    let row_end = x_start.saturating_add(out.len() as u32);
    let vp_x_end = vp.x0 + vp.w;
    let clip_x0 = x_start.max(vp.x0);
    let clip_x1 = row_end.min(vp_x_end);
    if clip_x0 >= clip_x1 {
        return;
    }

    let ly = y - vp.y0;
    let py = ((ly * SURFACE_HEIGHT) / vp.h) as i32;

    let driver = session.driver(vp.player_slot);
    let stage = session.stage();
    let biome = stage.biome();
    let pal = biome.palette();
    let player_z = driver.z_q8();
    let player_x = driver.x_q8();
    let dist_m = driver.distance_m();
    let cur_curve = stage.curve_at(dist_m + 18);
    let horizon_y = (BASE_HORIZON_Y + (i32::from(driver.camera_pitch_q8()) >> 8)).clamp(52, 98);
    let sky_scroll = driver.sky_scroll_q8() >> 7;
    let tick = session.tick_counter();

    // Pre-project billboards (props + traffic + rival human roadsters) touching scanline `py`.
    let mut proj = [ProjectedBillboard::EMPTY; MAX_SCANLINE_OBJS];
    let mut proj_count = 0usize;

    for prop in session.props() {
        if !prop.is_active() {
            continue;
        }
        let rel_z = prop.z_q8 - player_z;
        if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
            continue;
        }
        let dy = Z_PROJ_NUM / rel_z;
        if dy < 2 {
            continue;
        }
        let sy = horizon_y + dy;
        let scale_q8 = ((dy * Q8_ONE) / 46).clamp(16, 900);
        let h_px = prop_height_px(prop.kind, scale_q8);
        if py < sy - h_px - 2 || py > sy + 4 {
            continue;
        }
        let z_m = rel_z >> 8;
        let curve_shift = (cur_curve * z_m * z_m) >> 13;
        let sx = HALF_W + (((i32::from(prop.x_q8) - player_x) * dy) / 256) + curve_shift;
        let half_w_px = prop_half_width_px(prop.kind, scale_q8, dy);
        if proj_count < MAX_SCANLINE_OBJS {
            proj[proj_count] = ProjectedBillboard {
                kind: BillboardKind::Prop(prop.kind),
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: prop.variant,
                rel_z_q8: rel_z,
            };
            proj_count += 1;
        }
    }

    for car in session.traffic() {
        if !car.is_active() {
            continue;
        }
        let rel_z = car.z_q8 - player_z;
        if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
            continue;
        }
        let dy = Z_PROJ_NUM / rel_z;
        if dy < 2 {
            continue;
        }
        let sy = horizon_y + dy;
        let scale_q8 = ((dy * Q8_ONE) / 46).clamp(18, 860);
        let h_px = car_height_px(car.kind, scale_q8);
        if py < sy - h_px - 2 || py > sy + 3 {
            continue;
        }
        let z_m = rel_z >> 8;
        let curve_shift = (cur_curve * z_m * z_m) >> 13;
        let sx = HALF_W + (((i32::from(car.x_q8) - player_x) * dy) / 256) + curve_shift;
        let half_w_px = car_half_width_px(car.kind, scale_q8);
        if proj_count < MAX_SCANLINE_OBJS {
            proj[proj_count] = ProjectedBillboard {
                kind: BillboardKind::Car(car.kind),
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: car.color_idx,
                rel_z_q8: rel_z,
            };
            proj_count += 1;
        }
    }

    // Project rival human players' convertibles ahead on the shared highway!
    let active_count = usize::from(session.human_player_count().clamp(1, MAX_PLAYERS as u8));
    for rival_slot in 0..active_count {
        if rival_slot == vp.player_slot {
            continue;
        }
        let rival = session.driver(rival_slot);
        let rel_z = rival.z_q8() - player_z;
        if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
            continue;
        }
        let dy = Z_PROJ_NUM / rel_z;
        if dy < 2 {
            continue;
        }
        let sy = horizon_y + dy;
        let scale_q8 = ((dy * Q8_ONE) / 46).clamp(18, 860);
        let h_px = ((15 * scale_q8) >> 8).max(4);
        if py < sy - h_px - 2 || py > sy + 3 {
            continue;
        }
        let z_m = rel_z >> 8;
        let curve_shift = (cur_curve * z_m * z_m) >> 13;
        let sx = HALF_W + (((rival.x_q8() - player_x) * dy) / 256) + curve_shift;
        let half_w_px = ((17 * scale_q8) >> 8).max(4);
        if proj_count < MAX_SCANLINE_OBJS {
            proj[proj_count] = ProjectedBillboard {
                kind: BillboardKind::RivalRoadster,
                sx,
                sy,
                scale_q8,
                half_w_px,
                variant: rival_slot as u8,
                rel_z_q8: rel_z,
            };
            proj_count += 1;
        }
    }

    // Depth-sort active scanline billboards back-to-front (largest rel_z first).
    for i in 1..proj_count {
        let key = proj[i];
        let mut j = i;
        while j > 0 && proj[j - 1].rel_z_q8 < key.rel_z_q8 {
            proj[j] = proj[j - 1];
            j -= 1;
        }
        proj[j] = key;
    }

    // Precompute road scanline parameters when below the horizon.
    let is_road = py >= horizon_y;
    let (road_center_x, road_half_px, fork_gap_px, stripe_alt, curb_alt, dash_on) = if is_road {
        let dy = (py - horizon_y).max(1);
        let z_q8 = Z_PROJ_NUM / dy;
        let z_m = z_q8 >> 8;
        let world_m = dist_m + z_m;
        let curve_shift = (cur_curve * z_m * z_m) >> 13;
        let center_x = HALF_W - ((player_x * dy) / 256) + curve_shift;
        let half_px = ((ROAD_HALF_WIDTH_Q8 * dy) / 256).max(6);
        let fork_gap_q8 = stage.fork_gap_q8(world_m);
        let gap_px = (fork_gap_q8 * dy) / 256;
        let stripe_band = ((world_m >> 3) & 1) == 0;
        let curb_band = ((world_m >> 2) & 1) == 0;
        let dash = (world_m % 16) < 7;
        (center_x, half_px, gap_px, stripe_band, curb_band, dash)
    } else {
        (HALF_W, 0, 0, false, false, false)
    };

    let in_car_band = py >= 152;
    let car_cx = HALF_W + (i32::from(driver.steer_lean_q8()) >> 5);
    let speed_lines = driver.speed_kmh() >= 255 && py >= 18;
    let rank = if show_vp_hud {
        session.player_rank(vp.player_slot)
    } else {
        1
    };

    for x in clip_x0..clip_x1 {
        let out_idx = (x - x_start) as usize;
        let lx = x - vp.x0;
        let px = if vp.w == SURFACE_WIDTH {
            lx as i32
        } else {
            ((lx * SURFACE_WIDTH) / vp.w) as i32
        };

        // 1. Sky / OutRun Sun / Parallax Horizon OR Pseudo-3D Highway
        let mut color = if !is_road {
            sample_sky(biome, &pal, px, py, horizon_y, sky_scroll, tick)
        } else {
            sample_road(
                &pal,
                px,
                road_center_x,
                road_half_px,
                fork_gap_px,
                stripe_alt,
                curb_alt,
                dash_on,
            )
        };

        // 2. Depth-sorted 3D roadside billboards, NPC traffic & rival roadsters
        for item in proj.iter().take(proj_count) {
            if (px - item.sx).abs() <= item.half_w_px {
                let sampled = match item.kind {
                    BillboardKind::Prop(pk) => sample_prop(
                        pk,
                        px - item.sx,
                        py - item.sy,
                        item.scale_q8,
                        item.half_w_px,
                        item.variant,
                        tick,
                    ),
                    BillboardKind::Car(ck) => sample_traffic_car(
                        ck,
                        px - item.sx,
                        py - item.sy,
                        item.scale_q8,
                        item.half_w_px,
                        item.variant,
                    ),
                    BillboardKind::RivalRoadster => sample_rival_roadster(
                        px - item.sx,
                        py - item.sy,
                        item.scale_q8,
                        item.half_w_px,
                        item.variant as usize,
                    ),
                };
                if let Some(c) = sampled {
                    color = c;
                }
            }
        }

        // 3. Player Badger Roadster convertible (color-coded per slot)
        if in_car_band {
            if let Some(car_px) =
                sample_player_roadster(driver, vp.player_slot, tick, px, py, car_cx)
            {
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
        if show_vp_hud && ly < 11 {
            if let Some(hud_px) = sample_viewport_hud(vp.player_slot, rank, driver, lx, ly, vp.w) {
                color = hud_px;
            }
        }

        out[out_idx] = color;
    }
}

fn sample_sky(
    biome: BiomeKind,
    pal: &BiomePalette,
    px: i32,
    py: i32,
    horizon_y: i32,
    sky_scroll: i32,
    tick: u32,
) -> Color {
    // 1. Vertical 3-stop sky gradient
    let h = horizon_y.max(1);
    let mid_y = h / 2;
    let mut color = if py < mid_y {
        pal.sky_top
            .lerp(pal.sky_mid, py as u32, mid_y.max(1) as u32)
    } else {
        pal.sky_mid
            .lerp(pal.sky_bot, (py - mid_y) as u32, (h - mid_y).max(1) as u32)
    };

    // 2. Twinkling twilight stars in night/dusk biomes
    if pal.has_stars && py < h - 14 {
        let star_hash = ((px.wrapping_mul(37) ^ py.wrapping_mul(91)) + (px >> 3)) & 127;
        if star_hash == 0 {
            let twinkle = ((tick as i32 + px + py) & 15) > 4;
            if twinkle {
                color = Color::rgb(0xF6, 0xFA, 0xFF);
            }
        }
    }

    // 3. Iconic striped OutRun sunset sun!
    let sun_cx = 160 - (sky_scroll / 4).rem_euclid(320) + 160;
    let sun_x = sun_cx.rem_euclid(320);
    let sun_cy = horizon_y - 22;
    let sdx = px - sun_x;
    let sdy = py - sun_cy;
    let dist_sq = sdx * sdx + sdy * sdy;
    const SUN_R: i32 = 22;
    if dist_sq <= SUN_R * SUN_R {
        // Horizontal OutRun scanline cutouts across the lower half of the sun disc.
        let in_stripe_gap = sdy > 2 && ((sdy % 5) == 0 || (sdy > 11 && (sdy % 5) == 1));
        if !in_stripe_gap {
            let t = ((sdy + SUN_R) as u32).min((SUN_R * 2) as u32);
            color = pal.sun_top.lerp(pal.sun_bot, t, (SUN_R * 2) as u32);
        }
    } else if dist_sq <= (SUN_R + 7) * (SUN_R + 7) {
        // Soft sunset halo around the sun
        color = color.lerp(pal.sun_bot, 1, 4);
    }

    // 4. Two-layer parallax horizon silhouette
    let sx_far = (px + (sky_scroll / 2)).rem_euclid(160);
    let sx_near = (px + sky_scroll).rem_euclid(128);

    match biome {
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
            if py >= horizon_y - bldg_h {
                color = pal.horizon_near;
                let local_x = sx_near % 16;
                let local_y = horizon_y - py;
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
            if py >= horizon_y - ridge_h.max(3) - 6 && py < horizon_y - 6 {
                color = pal.horizon_far;
            }
            if py >= horizon_y - 6 {
                // Ocean water with sparkling sun reflection!
                let shimmer = ((px - sun_x).abs() < 26 + (horizon_y - py) * 2)
                    && (((px + (tick as i32) * 2 + py * 5) & 7) == 0);
                color = if shimmer {
                    pal.sun_top
                } else {
                    pal.horizon_near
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
            if py >= horizon_y - mesa_h {
                color = pal.horizon_far;
            }
            let near_h = 12 - (sx_near - 64).abs() / 7;
            if py >= horizon_y - near_h.max(3) {
                color = pal.horizon_near;
            }
        }
        BiomeKind::Valley | BiomeKind::AlpinePass => {
            // Twin layered mountain ranges
            let far_h = 24 - (sx_far - 80).abs() / 4;
            if py >= horizon_y - far_h.max(4) {
                color = pal.horizon_far;
            }
            let near_h = 15 - (sx_near - 64).abs() / 5;
            if py >= horizon_y - near_h.max(3) {
                color = pal.horizon_near;
            }
        }
    }

    color
}

#[allow(clippy::too_many_arguments)]
fn sample_road(
    pal: &BiomePalette,
    px: i32,
    center_x: i32,
    half_px: i32,
    fork_gap_px: i32,
    stripe_alt: bool,
    curb_alt: bool,
    dash_on: bool,
) -> Color {
    let dx = (px - center_x).abs();
    let curb_w = (half_px / 9).max(2);

    // Fork split zone: two diverging highways separated by a striped median island!
    if fork_gap_px > 2 {
        let outer_road = half_px + fork_gap_px;
        if dx < fork_gap_px {
            // Central fork median island (alternating chevron warning stripes)
            if dx >= fork_gap_px - curb_w {
                return if curb_alt { pal.curb_a } else { pal.curb_b };
            }
            return if stripe_alt {
                pal.ground_light
            } else {
                pal.ground_dark
            };
        }
        if dx <= outer_road {
            let local = dx - fork_gap_px;
            // Dashed lane line down the center of each branch road
            if dash_on && (local - half_px / 2).abs() <= (half_px / 28).max(1) {
                return pal.lane_mark;
            }
            return if stripe_alt {
                pal.road_light
            } else {
                pal.road_dark
            };
        }
        if dx <= outer_road + curb_w {
            return if curb_alt { pal.curb_a } else { pal.curb_b };
        }
        return if stripe_alt {
            pal.ground_light
        } else {
            pal.ground_dark
        };
    }

    // Standard 3-lane highway
    if dx <= half_px {
        // Two dashed lane dividers splitting the highway into 3 lanes
        let lane_div = half_px / 3;
        let line_half_w = (half_px / 36).max(1);
        if dash_on && (dx - lane_div).abs() <= line_half_w {
            return pal.lane_mark;
        }
        return if stripe_alt {
            pal.road_light
        } else {
            pal.road_dark
        };
    }
    if dx <= half_px + curb_w {
        return if curb_alt { pal.curb_a } else { pal.curb_b };
    }
    if stripe_alt {
        pal.ground_light
    } else {
        pal.ground_dark
    }
}

const fn prop_height_px(kind: PropKind, scale_q8: i32) -> i32 {
    let base = match kind {
        PropKind::PalmTree => 56,
        PropKind::PineTree => 48,
        PropKind::StreetLamp => 52,
        PropKind::NeonBillboard => 36,
        PropKind::Cactus => 30,
        PropKind::CanyonRock => 24,
        PropKind::ForkSign => 44,
        PropKind::CheckpointArch | PropKind::GoalArch => 58,
        PropKind::Empty => 0,
    };
    let h = (base * scale_q8) >> 8;
    if h < 4 {
        4
    } else {
        h
    }
}

const fn const_max_i32(a: i32, b: i32) -> i32 {
    if a > b {
        a
    } else {
        b
    }
}

const fn prop_half_width_px(kind: PropKind, scale_q8: i32, dy: i32) -> i32 {
    match kind {
        PropKind::CheckpointArch | PropKind::GoalArch | PropKind::ForkSign => {
            const_max_i32((ROAD_HALF_WIDTH_Q8 * dy) / 230, 14)
        }
        PropKind::PalmTree => const_max_i32((22 * scale_q8) >> 8, 4),
        PropKind::NeonBillboard => const_max_i32((20 * scale_q8) >> 8, 4),
        PropKind::PineTree | PropKind::CanyonRock => const_max_i32((16 * scale_q8) >> 8, 3),
        PropKind::Cactus | PropKind::StreetLamp => const_max_i32((12 * scale_q8) >> 8, 3),
        PropKind::Empty => 0,
    }
}

fn sample_prop(
    kind: PropKind,
    dx: i32,
    dy_from_base: i32,
    scale_q8: i32,
    half_w_px: i32,
    variant: u8,
    tick: u32,
) -> Option<Color> {
    let h = prop_height_px(kind, scale_q8);
    if dy_from_base > 2 || dy_from_base < -h {
        return None;
    }
    let up = -dy_from_base; // 0 at ground base, `h` at top

    match kind {
        PropKind::PalmTree => {
            // Gently curved palm trunk + tropical frond canopy
            let sway = if ((tick >> 3) & 1) == 0 { 1 } else { -1 };
            let bend = ((up * up) / (h * 4).max(1)) * if (variant & 1) == 0 { 1 } else { -1 };
            let trunk_w = (half_w_px / 6).max(1);
            if up < (h * 7) / 10 && (dx - bend).abs() <= trunk_w {
                return Some(if (up & 3) == 0 {
                    Color::rgb(0x52, 0x30, 0x1A)
                } else {
                    Color::rgb(0x7C, 0x4A, 0x26)
                });
            }
            // Lush swaying palm fronds
            let crown_y = (h * 74) / 100;
            let fdx = dx - bend - sway;
            let fdy = up - crown_y;
            if fdy >= -h / 5 && fdy <= h / 4 {
                let arch = (fdx.abs() * fdx.abs()) / (half_w_px * 2).max(1);
                if (fdy + arch).abs() <= (h / 10).max(2) && fdx.abs() <= half_w_px {
                    return Some(if fdy > 0 {
                        Color::rgb(0x28, 0xA8, 0x48)
                    } else {
                        Color::rgb(0x16, 0x6E, 0x34)
                    });
                }
            }
            None
        }
        PropKind::Cactus => {
            let trunk_w = (half_w_px / 3).max(2);
            if dx.abs() <= trunk_w {
                return Some(if dx < 0 {
                    Color::rgb(0x36, 0x9C, 0x4A)
                } else {
                    Color::rgb(0x22, 0x6E, 0x34)
                });
            }
            // Classic saguaro arms
            let arm_y = h / 2;
            if up >= arm_y && up <= (h * 4) / 5 && dx.abs() >= half_w_px - trunk_w {
                return Some(Color::rgb(0x2C, 0x86, 0x40));
            }
            if (up - arm_y).abs() <= trunk_w && dx.abs() <= half_w_px {
                return Some(Color::rgb(0x2C, 0x86, 0x40));
            }
            None
        }
        PropKind::PineTree => {
            if up < h / 5 && dx.abs() <= (half_w_px / 5).max(1) {
                return Some(Color::rgb(0x58, 0x36, 0x20));
            }
            if up >= h / 5 {
                let frac = ((h - up) * half_w_px) / (h * 4 / 5).max(1);
                if dx.abs() <= frac.max(1) {
                    return Some(if (up & 4) == 0 {
                        Color::rgb(0x1C, 0x62, 0x38)
                    } else {
                        Color::rgb(0x12, 0x44, 0x28)
                    });
                }
            }
            None
        }
        PropKind::CanyonRock => {
            let top_w = (half_w_px * (h - up / 2)) / h.max(1);
            if dx.abs() <= top_w.max(2) {
                return Some(if dx < 0 {
                    Color::rgb(0xC6, 0x62, 0x3A)
                } else {
                    Color::rgb(0x7E, 0x38, 0x26)
                });
            }
            None
        }
        PropKind::NeonBillboard => {
            // Twin steel posts + glowing 80s sunset/cyan billboard panel
            let post_x = (half_w_px * 2) / 3;
            if up < h / 3 {
                if (dx.abs() - post_x).abs() <= 1 {
                    return Some(Color::rgb(0x64, 0x6C, 0x82));
                }
                return None;
            }
            let border = (half_w_px / 7).max(1);
            if dx.abs() >= half_w_px - border || up <= h / 3 + border || up >= h - border {
                return Some(if (variant & 1) == 0 {
                    ACCENT_CYAN
                } else {
                    ACCENT_PINK
                });
            }
            // Retro striped neon interior
            Some(if ((up + (tick as i32 >> 2)) & 4) == 0 {
                Color::rgb(0x28, 0x12, 0x4C)
            } else if (variant & 1) == 0 {
                ACCENT_SUNSET
            } else {
                Color::rgb(0x46, 0x20, 0x7A)
            })
        }
        PropKind::StreetLamp => {
            let pole_w = (half_w_px / 6).max(1);
            if dx.abs() <= pole_w {
                return Some(Color::rgb(0x68, 0x70, 0x88));
            }
            // Overhead lamp arm + glowing neon bulb
            if up >= h - 4 && dx.abs() <= half_w_px {
                return Some(if dx.abs() >= half_w_px / 2 {
                    ACCENT_CYAN
                } else {
                    Color::rgb(0x88, 0x92, 0xAA)
                });
            }
            None
        }
        PropKind::ForkSign => {
            // Overhead gantry with bright Left/Right directional chevrons
            let pillar_w = (half_w_px / 14).max(2);
            if (dx.abs() - half_w_px).abs() <= pillar_w {
                return Some(Color::rgb(0xD8, 0xDE, 0xEC));
            }
            if up >= (h * 62) / 100 && up <= (h * 92) / 100 {
                let blink = ((tick >> 3) & 1) == 0;
                if dx.abs() <= 2 {
                    return Some(Color::rgb(0xF8, 0xF8, 0xFC));
                }
                if dx < 0 {
                    return Some(if blink {
                        ACCENT_CYAN
                    } else {
                        Color::rgb(0x16, 0x6A, 0x94)
                    });
                }
                return Some(if !blink {
                    ACCENT_PINK
                } else {
                    Color::rgb(0x9C, 0x22, 0x58)
                });
            }
            None
        }
        PropKind::CheckpointArch | PropKind::GoalArch => {
            let pillar_w = (half_w_px / 12).max(2);
            if (dx.abs() - half_w_px).abs() <= pillar_w {
                return Some(if (up & 4) == 0 {
                    Color::rgb(0xF6, 0xF6, 0xFC)
                } else {
                    ACCENT_RED
                });
            }
            if up >= (h * 68) / 100 && up <= (h * 95) / 100 {
                let is_goal = matches!(kind, PropKind::GoalArch);
                if is_goal {
                    // Classic checkered racing finish banner
                    let cell = (((dx + half_w_px) / 4) + (up / 4)) & 1;
                    return Some(if cell == 0 {
                        Color::rgb(0xFC, 0xFC, 0xFE)
                    } else {
                        Color::rgb(0x16, 0x16, 0x22)
                    });
                }
                // Glowing sunset CHECKPOINT banner
                return Some(if up >= (h * 88) / 100 || up <= (h * 72) / 100 {
                    ACCENT_GOLD
                } else {
                    Color::rgb(0xC8, 0x22, 0x4C)
                });
            }
            None
        }
        PropKind::Empty => None,
    }
}

const fn car_height_px(kind: CarKind, scale_q8: i32) -> i32 {
    let base = match kind {
        CarKind::Compact => 18,
        CarKind::Coupe => 16,
        CarKind::Van => 24,
        CarKind::Empty => 0,
    };
    let h = (base * scale_q8) >> 8;
    if h < 4 {
        4
    } else {
        h
    }
}

const fn car_half_width_px(kind: CarKind, scale_q8: i32) -> i32 {
    let base = match kind {
        CarKind::Compact => 14,
        CarKind::Coupe => 16,
        CarKind::Van => 15,
        CarKind::Empty => 0,
    };
    let w = (base * scale_q8) >> 8;
    if w < 3 {
        3
    } else {
        w
    }
}

fn sample_traffic_car(
    kind: CarKind,
    dx: i32,
    dy_from_base: i32,
    scale_q8: i32,
    half_w_px: i32,
    color_idx: u8,
) -> Option<Color> {
    let h = car_height_px(kind, scale_q8);
    if dy_from_base > 2 || dy_from_base < -h {
        return None;
    }
    let up = -dy_from_base;
    let body_color = TRAFFIC_COLORS[(color_idx as usize) % TRAFFIC_COLORS.len()];

    // Ground drop shadow
    if dy_from_base >= 0 {
        return Some(Color::rgb(0x18, 0x16, 0x24));
    }
    // Rear tires
    if up <= h / 4 && dx.abs() >= (half_w_px * 5) / 8 {
        return Some(Color::rgb(0x16, 0x18, 0x20));
    }
    // Lower chassis + glowing red taillights + rear bumper
    if up <= (h * 56) / 100 {
        if up >= (h * 34) / 100 && up <= (h * 48) / 100 && dx.abs() >= (half_w_px * 5) / 9 {
            return Some(Color::rgb(0xFF, 0x2C, 0x34));
        }
        if up <= h / 4 {
            return Some(Color::rgb(0x28, 0x2C, 0x3A));
        }
        return Some(body_color);
    }
    // Upper cabin & tinted rear windshield
    let roof_half_w = match kind {
        CarKind::Van => (half_w_px * 8) / 9,
        _ => (half_w_px * 2) / 3,
    };
    if dx.abs() <= roof_half_w {
        if dx.abs() <= (roof_half_w * 4) / 5 && up < (h * 88) / 100 {
            return Some(Color::rgb(0x22, 0x34, 0x52)); // Tinted rear window
        }
        return Some(body_color);
    }
    None
}

fn sample_player_roadster(
    driver: &DriverState,
    slot: usize,
    tick_counter: u32,
    px: i32,
    py: i32,
    car_cx: i32,
) -> Option<Color> {
    let base_y = 192;
    let dx = px - car_cx;
    let up = base_y - py; // 0 at tires bottom, ~36 at windshield/driver top
    if !(-4..=38).contains(&up) || dx.abs() > 44 {
        return None;
    }

    let (body_paint, body_highlight, _badge) = PLAYER_PALETTES[slot.min(MAX_PLAYERS - 1)];

    // Tire smoke / drift sparks / off-road sand plumes
    let tick = tick_counter as i32;
    if (driver.is_drifting() || driver.is_offroad()) && up <= 8 && (24..=42).contains(&dx.abs()) {
        let puff = ((px * 5 + py * 3 + tick * 7) & 7) < 4;
        if puff {
            return Some(if driver.is_offroad() {
                Color::rgb(0xDC, 0xB8, 0x7A)
            } else {
                Color::rgb(0xEA, 0xEE, 0xF8)
            });
        }
    }

    // Ground drop shadow
    if up <= 0 && dx.abs() <= 30 {
        return Some(Color::rgb(0x16, 0x12, 0x20));
    }

    // Wide rear sports tires (with animated tread shimmer when moving)
    if (1..=10).contains(&up) && (16..=29).contains(&dx.abs()) {
        let tread = driver.speed_kmh() > 10 && (((up + (tick >> 1)) & 3) == 0);
        return Some(if tread {
            Color::rgb(0x28, 0x2C, 0x38)
        } else {
            Color::rgb(0x12, 0x14, 0x1C)
        });
    }

    // Rear diffuser & quad chrome exhaust tips
    if (2..=6).contains(&up) && dx.abs() <= 15 {
        if (7..=12).contains(&dx.abs()) && (3..=5).contains(&up) {
            return Some(Color::rgb(0xD8, 0xE2, 0xF0)); // Chrome exhaust
        }
        return Some(Color::rgb(0x24, 0x22, 0x2C));
    }

    // Widebody exotic roadster rear deck & fenders (color-coded per player)
    if (7..=19).contains(&up) {
        let half_w = if up <= 13 { 28 } else { 25 - (up - 13) / 2 };
        if dx.abs() <= half_w {
            // Iconic 80s louvered taillight grille across the rear
            if (11..=14).contains(&up) && dx.abs() >= 11 && dx.abs() <= 24 {
                let brake = driver.is_braking();
                if (up == 12 || up == 13) && (dx.abs() >= 15 || brake) {
                    return Some(if brake {
                        Color::rgb(0xFF, 0x4E, 0x38)
                    } else {
                        Color::rgb(0xE8, 0x22, 0x2E)
                    });
                }
                return Some(Color::rgb(0x26, 0x16, 0x1E)); // Dark rear louver grille
            }
            // Golden license plate in the center
            if (8..=11).contains(&up) && dx.abs() <= 5 {
                return Some(ACCENT_GOLD);
            }
            // Sunlit top highlight along the rear deck
            if up >= 18 {
                return Some(body_highlight);
            }
            // Signature roadster body paint
            return Some(body_paint);
        }
    }

    // Open-top convertible cockpit, windshield frame, and Badger driver!
    if (20..=32).contains(&up) {
        let cabin_w = 21 - (up - 20) / 3;
        if dx.abs() <= cabin_w {
            // Chrome windshield surround on edges & top
            if dx.abs() >= cabin_w - 1 || up == 32 {
                return Some(Color::rgb(0xE8, 0xEE, 0xF8));
            }

            // Badger driver (left seat, `dx ~ -7`) with black-and-white stripes + fluttering scarf!
            let bdx = dx + 7;
            let bdy = up - 26;
            if bdx * bdx + bdy * bdy <= 20 {
                if bdx.abs() <= 1 {
                    return Some(Color::rgb(0xF8, 0xFA, 0xFE)); // White badger blaze
                }
                if bdx.abs() <= 3 {
                    return Some(Color::rgb(0x1E, 0x22, 0x30)); // Dark badger stripes
                }
                return Some(Color::rgb(0xEA, 0xEE, 0xF6));
            }
            // Fluttering golden-pink sunset scarf streaming in the breeze
            let flutter = if ((tick >> 2) & 1) == 0 { 1 } else { -1 };
            if (21..=23).contains(&(up + flutter)) && (-15..=-10).contains(&dx) {
                return Some(ACCENT_GOLD);
            }

            // Co-pilot silhouette (right seat, `dx ~ +7`)
            let pdx = dx - 7;
            let pdy = up - 25;
            if pdx * pdx + pdy * pdy <= 16 {
                return Some(if pdy >= 1 {
                    Color::rgb(0xF4, 0xC6, 0x62) // Sunlit hair in the wind
                } else {
                    Color::rgb(0xFF, 0x68, 0x8A) // 80s coral jacket
                });
            }

            // Dark convertible interior + subtle blue-tinted windshield glass
            return Some(if up >= 27 {
                Color::rgb(0x32, 0x4E, 0x72)
            } else {
                Color::rgb(0x20, 0x1A, 0x28)
            });
        }
    }

    None
}

/// Renders another human player's convertible roadster as a depth-sorted 3D billboard.
fn sample_rival_roadster(
    dx: i32,
    dy: i32,
    scale_q8: i32,
    half_w: i32,
    rival_slot: usize,
) -> Option<Color> {
    let h = ((15 * scale_q8) >> 8).max(4);
    let up = -dy;
    if up < 0 || up > h {
        return None;
    }

    let (body_paint, body_highlight, _) = PLAYER_PALETTES[rival_slot.min(MAX_PLAYERS - 1)];

    // Ground shadow + wide rear tires
    if up <= (h / 5).max(1) {
        if dx.abs() <= half_w && dx.abs() >= (half_w * 5) / 10 {
            return Some(Color::rgb(0x14, 0x14, 0x1E));
        }
        return if dx.abs() <= (half_w * 9) / 10 {
            Some(Color::rgb(0x1E, 0x18, 0x28))
        } else {
            None
        };
    }

    // Open-top convertible cockpit & twin headrests
    let deck_top = (h * 64) / 100;
    if up > deck_top {
        let cabin_w = (half_w * 72) / 100;
        if dx.abs() > cabin_w {
            return None;
        }
        if up == h || dx.abs() >= cabin_w - 1 {
            return Some(Color::rgb(0xE8, 0xEE, 0xF8)); // Chrome windshield frame
        }
        // Badger driver silhouette on left
        if (dx + (cabin_w / 3)).abs() <= (cabin_w / 5).max(1) {
            return Some(Color::rgb(0xF0, 0xF4, 0xFC));
        }
        return Some(Color::rgb(0x28, 0x3C, 0x5C));
    }

    // Sleek exotic rear deck, taillights & license plate
    if dx.abs() <= half_w {
        let tail_y = (h * 42) / 100;
        if (up - tail_y).abs() <= 1 && dx.abs() >= (half_w * 42) / 100 {
            return Some(Color::rgb(0xFF, 0x2C, 0x38));
        }
        if up <= tail_y && dx.abs() <= (half_w / 5).max(1) {
            return Some(ACCENT_GOLD);
        }
        if up >= deck_top - 1 {
            return Some(body_highlight);
        }
        return Some(body_paint);
    }
    None
}

/// Compact per-viewport splitscreen HUD badge (`P1 1ST` left, `285 HI` right).
fn sample_viewport_hud(
    slot: usize,
    rank: u8,
    driver: &DriverState,
    lx: u32,
    ly: u32,
    vp_w: u32,
) -> Option<Color> {
    if !(2..=9).contains(&ly) {
        return None;
    }
    let badge_accent = PLAYER_PALETTES[slot.min(MAX_PLAYERS - 1)].2;
    let bg = Color::rgb(0x12, 0x0A, 0x22);

    // Top-left badge: "P1 1ST" (width 30px at x=3..33)
    if (3..33).contains(&lx) {
        let gy = ly.wrapping_sub(3);
        if ly == 2 || ly == 9 || lx == 3 || lx == 32 {
            return Some(badge_accent);
        }
        let mut buf = [b' '; 6];
        buf[0] = b'P';
        buf[1] = b'1' + (slot as u8);
        buf[2] = b' ';
        let (r0, r1, r2) = match rank {
            1 => (b'1', b'S', b'T'),
            2 => (b'2', b'N', b'D'),
            3 => (b'3', b'R', b'D'),
            _ => (b'4', b'T', b'H'),
        };
        buf[3] = r0;
        buf[4] = r1;
        buf[5] = r2;
        if let Some(tx) = lx.checked_sub(5) {
            if let Some(on) = sample_mini_text(&buf, tx, gy) {
                if on {
                    return Some(if lx < 15 { badge_accent } else { ACCENT_GOLD });
                }
            }
        }
        return Some(bg);
    }

    // Top-right badge: "285 HI" (width 30px at x=vp_w-33..vp_w-3)
    let rx0 = vp_w.saturating_sub(33);
    let rx1 = vp_w.saturating_sub(3);
    if lx >= rx0 && lx < rx1 {
        let gy = ly.wrapping_sub(3);
        if ly == 2 || ly == 9 || lx == rx0 || lx == rx1 - 1 {
            return Some(ACCENT_CYAN);
        }
        let kmh = driver.speed_kmh().min(999);
        let d0 = b'0' + ((kmh / 100) % 10) as u8;
        let d1 = b'0' + ((kmh / 10) % 10) as u8;
        let d2 = b'0' + (kmh % 10) as u8;
        let (g0, g1) = if driver.is_high_gear() {
            (b'H', b'I')
        } else {
            (b'L', b'O')
        };
        let buf = [d0, d1, d2, b' ', g0, g1];
        if let Some(tx) = lx.checked_sub(rx0 + 2) {
            if let Some(on) = sample_mini_text(&buf, tx, gy) {
                if on {
                    return Some(if kmh >= 240 {
                        ACCENT_CYAN
                    } else {
                        Color::rgb(0xF4, 0xF6, 0xFC)
                    });
                }
            }
        }
        return Some(bg);
    }

    None
}

/// Retro synthwave 3-player standings panel rendered in the 4th quadrant during 3P splitscreen.
#[allow(clippy::too_many_arguments)]
fn render_standings_quadrant(
    session: &BadgerSunsetSession,
    qx0: u32,
    qy0: u32,
    qw: u32,
    qh: u32,
    x_start: u32,
    y: u32,
    out: &mut [Color],
) {
    let row_end = x_start.saturating_add(out.len() as u32);
    let clip_x0 = x_start.max(qx0);
    let clip_x1 = row_end.min(qx0 + qw);
    if clip_x0 >= clip_x1 {
        return;
    }

    let ly = y - qy0;
    // Build rank-ordered slots (0..3)
    let mut order = [0usize, 1, 2];
    for i in 0..3 {
        for j in (i + 1)..3 {
            if session.player_rank(order[j]) < session.player_rank(order[i]) {
                order.swap(i, j);
            }
        }
    }

    let bg = Color::rgb(0x16, 0x0A, 0x2A).lerp(Color::rgb(0x2A, 0x10, 0x3E), ly, qh.max(1));

    for x in clip_x0..clip_x1 {
        let lx = x - qx0;
        let mut color = bg;

        // Subtle synthwave horizon grid lines in the lower half
        if ly > 66 && (ly % 8 == 0 || ((lx + (ly / 2)) % 16 == 0)) {
            color = Color::rgb(0x3E, 0x18, 0x5A);
        }

        // Header: "3P SUNSET"
        if (10..15).contains(&ly) && lx >= 16 {
            if let Some(true) = sample_mini_text(b"3P SUNSET", lx - 16, ly - 10) {
                color = ACCENT_SUNSET;
            }
        }

        // Live standings rows: "1ST P1 245", "2ND P2 220", "3RD P3 190"
        for (row_idx, &slot) in order.iter().enumerate() {
            let ry0 = 26 + (row_idx as u32) * 14;
            if ly >= ry0 && ly < ry0 + 5 && lx >= 16 {
                let kmh = session.driver(slot).speed_kmh().min(999);
                let (r0, r1, r2) = match row_idx {
                    0 => (b'1', b'S', b'T'),
                    1 => (b'2', b'N', b'D'),
                    _ => (b'3', b'R', b'D'),
                };
                let line = [
                    r0,
                    r1,
                    r2,
                    b' ',
                    b'P',
                    b'1' + (slot as u8),
                    b' ',
                    b'0' + ((kmh / 100) % 10) as u8,
                    b'0' + ((kmh / 10) % 10) as u8,
                    b'0' + (kmh % 10) as u8,
                ];
                if let Some(true) = sample_mini_text(&line, lx - 16, ly - ry0) {
                    color = PLAYER_PALETTES[slot].2;
                }
            }
        }

        out[(x - x_start) as usize] = color;
    }
}

/// Samples a compact 3×5 bitmap string (`4 px` horizontal stride per glyph).
fn sample_mini_text(text: &[u8], rx: u32, ry: u32) -> Option<bool> {
    if ry >= 5 {
        return None;
    }
    let char_idx = (rx / 4) as usize;
    let cx = rx % 4;
    if char_idx >= text.len() || cx >= 3 {
        return Some(false);
    }
    let rows = mini_glyph_3x5(text[char_idx]);
    let bit = (rows[ry as usize] >> (2 - cx)) & 1;
    Some(bit != 0)
}

const fn mini_glyph_3x5(ch: u8) -> [u8; 5] {
    match ch {
        b'0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        b'1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        b'2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        b'3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        b'4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        b'5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        b'6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        b'7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        b'8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        b'9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        b'D' => [0b110, 0b101, 0b101, 0b101, 0b110],
        b'E' => [0b111, 0b100, 0b110, 0b100, 0b111],
        b'H' => [0b101, 0b101, 0b111, 0b101, 0b101],
        b'I' => [0b111, 0b010, 0b010, 0b010, 0b111],
        b'L' => [0b100, 0b100, 0b100, 0b100, 0b111],
        b'N' => [0b111, 0b101, 0b101, 0b101, 0b101],
        b'O' => [0b111, 0b101, 0b101, 0b101, 0b111],
        b'P' => [0b111, 0b101, 0b111, 0b100, 0b100],
        b'R' => [0b111, 0b101, 0b110, 0b101, 0b101],
        b'S' => [0b111, 0b100, 0b111, 0b001, 0b111],
        b'T' => [0b111, 0b010, 0b010, 0b010, 0b010],
        b'U' => [0b101, 0b101, 0b101, 0b101, 0b111],
        _ => [0, 0, 0, 0, 0],
    }
}
