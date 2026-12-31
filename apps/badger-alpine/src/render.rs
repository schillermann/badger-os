//! Fast scanline-accelerated 3D pseudo-3D alpine downhill renderer implementing
//! [`MediaSurfaceSource`] and [`GameHud`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap,
//! zero-float).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::course::{CourseId, ObjectKind, DRAW_DISTANCE_M, MAX_OBJECTS, PISTE_HALF_WIDTH_Q8};
use crate::engine::{BadgerAlpineSession, GamePhase};
use crate::math::{Q8_ONE, SURFACE_HEIGHT, SURFACE_WIDTH};

/// Stable [`MediaSurfaceSource`] surface identifier for Badger Alpine (`"BALP"`).
pub const BADGER_ALPINE_SURFACE_ID: u32 = 0x4241_4C50;

/// Focal/height constant mapping scanline `dy = y - horizon_y` to depth `z_q8 = Z_PROJ_NUM / dy`.
/// At `dy = 134` (bottom of screen), `z ≈ 3.1 m`; at `dy = 3` (horizon), `z ≈ 140 m`.
const Z_PROJ_NUM: i32 = 108_000;
/// Base horizon Y pixel before hill pitch and jump elevation.
const BASE_HORIZON_Y: i32 = 66;
/// Half screen width (`160 px`).
const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;

const SNOW_LIGHT: Color = Color::rgb(0xF4, 0xF9, 0xFF);
const SNOW_MID: Color = Color::rgb(0xE2, 0xEE, 0xFC);
const SNOW_OFF_LIGHT: Color = Color::rgb(0xC2, 0xD8, 0xF2);
const SNOW_OFF_DARK: Color = Color::rgb(0xAE, 0xC6, 0xE6);
const SNOW_SHADOW: Color = Color::rgb(0x8A, 0xA6, 0xCC);
const TRACK_GROOVE: Color = Color::rgb(0xB8, 0xCE, 0xEA);
const EDGE_RED: Color = Color::rgb(0xE8, 0x2C, 0x38);
const EDGE_BLUE: Color = Color::rgb(0x1E, 0x72, 0xE8);
const ICE_BRIGHT: Color = Color::rgb(0x9C, 0xEC, 0xFF);
const ICE_DEEP: Color = Color::rgb(0x46, 0xB8, 0xEC);

const PINE_DARK: Color = Color::rgb(0x14, 0x44, 0x28);
const PINE_MID: Color = Color::rgb(0x1E, 0x64, 0x38);
const PINE_SNOW: Color = Color::rgb(0xEE, 0xF6, 0xFF);
const TRUNK_BROWN: Color = Color::rgb(0x5A, 0x36, 0x1E);

const ROCK_DARK: Color = Color::rgb(0x4A, 0x54, 0x66);
const ROCK_LIGHT: Color = Color::rgb(0x7C, 0x88, 0x9E);

const ACCENT_ICE: Color = Color::rgb(0x38, 0xD8, 0xFF);
const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xD2, 0x28);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x40, 0x48);

#[derive(Clone, Copy)]
struct ProjectedObj {
    kind: ObjectKind,
    sx: i32,
    sy: i32,
    scale_q8: i32,
    half_w_px: i32,
    flags: u8,
    rel_z_q8: i32,
}

impl ProjectedObj {
    const EMPTY: Self = Self {
        kind: ObjectKind::Empty,
        sx: 0,
        sy: 0,
        scale_q8: 0,
        half_w_px: 0,
        flags: 0,
        rel_z_q8: 0,
    };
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
                *slot = Color::rgb(0x06, 0x0C, 0x18);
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

        // Pre-project only the objects whose vertical screen bounding box intersects scanline `py`.
        let mut proj = [ProjectedObj::EMPTY; MAX_OBJECTS];
        let mut proj_count = 0usize;
        let cur_curve = course.curve_at(self.distance_m() + 20);

        for obj in self.objects() {
            if !obj.is_active() {
                continue;
            }
            let rel_z = obj.z_q8 - player_z;
            if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
                continue;
            }
            let dy = Z_PROJ_NUM / rel_z;
            if dy < 2 {
                continue;
            }
            let sy = horizon_base + dy;
            let scale_q8 = ((dy * Q8_ONE) / 48).clamp(18, 860);
            let h_px = sprite_height_px(obj.kind, scale_q8);
            if py < sy - h_px - 2 || py > sy + 6 {
                continue;
            }

            let z_m = rel_z >> 8;
            let curve_shift = (cur_curve * z_m * z_m) >> 13;
            let sx = HALF_W + (((i32::from(obj.x_q8) - player_x) * dy) / 260) + curve_shift;
            let half_w_px = ((i32::from(obj.half_w_q8) * dy) / 260).max(4);

            proj[proj_count] = ProjectedObj {
                kind: obj.kind,
                sx,
                sy,
                scale_q8,
                half_w_px,
                flags: obj.flags,
                rel_z_q8: rel_z,
            };
            proj_count += 1;
        }

        // Depth-sort intersecting objects near-to-far (frontmost first for early-exit sampling).
        for i in 1..proj_count {
            let key = proj[i];
            let mut j = i;
            while j > 0 && proj[j - 1].rel_z_q8 > key.rel_z_q8 {
                proj[j] = proj[j - 1];
                j -= 1;
            }
            proj[j] = key;
        }

        let skier_y = 168 - jump_px;
        let skier_row_active =
            (skier_y - 34..=skier_y + 16).contains(&py) || (164..=176).contains(&py); // shadow on ground when airborne
        let speed_kmh = self.speed_kmh();
        let tick = self.tick_counter();

        for (i, slot) in out.iter_mut().enumerate() {
            let x = x_start.saturating_add(i as u32);
            if x >= SURFACE_WIDTH {
                *slot = Color::rgb(0x06, 0x0C, 0x18);
                continue;
            }
            let px = x as i32;

            // Subtle camera bank tilt when carving hard left/right.
            let roll = ((px - HALF_W) * lean) >> 13;
            let horiz_y = horizon_base + roll;

            // 1. Foreground Badger skier + snow spray (always closest to camera).
            if skier_row_active {
                if let Some(c) = sample_badger_skier(self, px, py, skier_y, tick) {
                    *slot = c;
                    continue;
                }
            }

            // 2. Depth-sorted 3D billboard objects (nearest first).
            let mut hit_obj = None;
            for obj in &proj[..proj_count] {
                if let Some(c) = sample_projected_object(obj, px, py, tick) {
                    hit_obj = Some(c);
                    break;
                }
            }
            if let Some(c) = hit_obj {
                *slot = c;
                continue;
            }

            // 3. Sky & parallax snow-capped alpine mountains above horizon, or 3D snow slope below.
            let mut color = if py < horiz_y {
                sample_sky_and_mountains(course, px, py, horiz_y, player_x, cur_curve)
            } else {
                sample_snow_slope(self, px, py, horiz_y, cur_curve)
            };

            // 4. High-speed alpine wind streaks near screen edges (> 105 km/h).
            if speed_kmh >= 105 && (px < 36 || px > SURFACE_WIDTH as i32 - 36) {
                let streak_hash = ((py * 17 + (tick as i32) * 7) ^ (px * 13)) & 63;
                if streak_hash == 0 {
                    color = color.lerp(Color::rgb(0xFF, 0xFF, 0xFF), 2, 3);
                }
            }

            *slot = color;
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != BADGER_ALPINE_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let is_de = self.language() == LanguageTag::DE;
        Some(match self.phase() {
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_ICE,
            }),
            GamePhase::Finished => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "ZIEL!" } else { "FINISH!" }),
                accent: ACCENT_GOLD,
            }),
            GamePhase::GameOver => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "STURZ!" } else { "WIPEOUT" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => hud,
        })
    }
}

const fn sprite_height_px(kind: ObjectKind, scale_q8: i32) -> i32 {
    let base = match kind {
        ObjectKind::PineTree => 46,
        ObjectKind::Boulder => 18,
        ObjectKind::SlalomGate => 26,
        ObjectKind::JumpRamp => 14,
        ObjectKind::IcePatch => 8,
        ObjectKind::FinishArch => 48,
        ObjectKind::Empty => 0,
    };
    let h = (base * scale_q8) >> 8;
    if h < 4 {
        4
    } else {
        h
    }
}

fn sample_sky_and_mountains(
    course: CourseId,
    px: i32,
    py: i32,
    horiz_y: i32,
    player_x: i32,
    cur_curve: i32,
) -> Color {
    let (sky_top, sky_mid, sky_bot) = course.sky_colors();

    // Parallax mountain range #1 (nearer, bold snow-capped alpine peaks).
    let scroll_near = (player_x >> 4) + (cur_curve >> 2);
    let mx1 = (px + scroll_near).rem_euclid(160);
    let ridge1 = 26 - (mx1 - 80).abs() / 3 - ((mx1 * 3) & 7) / 3;
    let peak1_y = horiz_y - ridge1.max(4);
    if py >= peak1_y {
        let depth = py - peak1_y;
        // Snow-capped upper ridges, cool alpine rock & shadow on the right face.
        let sunlit = mx1 < 80;
        if depth < 9 {
            return if sunlit {
                Color::rgb(0xF6, 0xFA, 0xFF)
            } else {
                Color::rgb(0xC6, 0xDA, 0xF2)
            };
        }
        return if sunlit {
            Color::rgb(0x74, 0x94, 0xBE)
        } else {
            Color::rgb(0x4E, 0x6A, 0x96)
        };
    }

    // Parallax mountain range #2 (distant misty peaks behind range #1).
    let scroll_far = scroll_near / 2 + 48;
    let mx2 = (px + scroll_far).rem_euclid(128);
    let ridge2 = 34 - (mx2 - 64).abs() / 2;
    let peak2_y = horiz_y - ridge2.max(6);
    if py >= peak2_y {
        let depth = py - peak2_y;
        return if depth < 8 {
            Color::rgb(0xD8, 0xE8, 0xFA)
        } else {
            Color::rgb(0x8E, 0xAE, 0xD6)
        };
    }

    // Bright alpine sun in the upper-right sky.
    let sun_dx = px - 258;
    let sun_dy = py - 24;
    let sun_d2 = sun_dx * sun_dx + sun_dy * sun_dy;
    if sun_d2 <= 64 {
        return Color::rgb(0xFF, 0xFC, 0xDE);
    }
    if sun_d2 <= 196 {
        return Color::rgb(0xFF, 0xEE, 0xB8).lerp(sky_mid, (sun_d2 - 64) as u32, 132);
    }

    // Smooth vertical sky gradient.
    let h = horiz_y.max(1) as u32;
    let y_u = py.max(0) as u32;
    if y_u < h / 2 {
        sky_top.lerp(sky_mid, y_u, (h / 2).max(1))
    } else {
        sky_mid.lerp(sky_bot, y_u - h / 2, (h - h / 2).max(1))
    }
}

fn sample_snow_slope(
    session: &BadgerAlpineSession,
    px: i32,
    py: i32,
    horiz_y: i32,
    cur_curve: i32,
) -> Color {
    let dy = (py - horiz_y).max(1);
    let rel_z_q8 = Z_PROJ_NUM / dy;
    let world_z_m = (session.player_z_q8() + rel_z_q8) >> 8;
    let rel_z_m = rel_z_q8 >> 8;

    // Curved 3D piste centerline in screen pixels.
    let curve_shift = (cur_curve * rel_z_m * rel_z_m) >> 13;
    let road_cx = HALF_W - ((session.player_x_q8() * dy) / 260) + curve_shift;
    let piste_half_px = ((PISTE_HALF_WIDTH_Q8 * dy) / 260).max(8);
    let dist_from_center = (px - road_cx).abs();

    // Alternating 8-meter corduroy snow bands for visceral downhill speed sensation.
    let band_alt = ((world_z_m >> 3) & 1) == 0;

    // Twin fresh ski carve tracks in the foreground behind the skier.
    if py >= 168 && !session.is_airborne() {
        let trail_idx = ((py - 168) / 4).min(7) as usize;
        let trail_x = i32::from(session.skier_trail()[trail_idx]);
        let track_cx = HALF_W + (((trail_x - session.player_x_q8()) * dy) / 260);
        let d_track = (px - track_cx).abs();
        if d_track == 4 || d_track == 5 {
            return TRACK_GROOVE;
        }
    }

    // Crisp red & blue alpine piste boundary markers along the groomed edges.
    let edge_dist = (dist_from_center - piste_half_px).abs();
    if edge_dist <= (dy / 44).max(1) {
        return if band_alt { EDGE_RED } else { EDGE_BLUE };
    }

    if dist_from_center < piste_half_px {
        // Groomed alpine piste with subtle vertical corduroy lines.
        let corduroy = ((px - road_cx) * 12 / piste_half_px.max(1)).abs() & 1 == 0;
        if band_alt {
            if corduroy {
                SNOW_LIGHT
            } else {
                Color::rgb(0xEC, 0xF4, 0xFE)
            }
        } else if corduroy {
            SNOW_MID
        } else {
            Color::rgb(0xD8, 0xE6, 0xFA)
        }
    } else {
        // Deep off-piste powder outside the groomed piste edges.
        if band_alt {
            SNOW_OFF_LIGHT
        } else {
            SNOW_OFF_DARK
        }
    }
}

fn sample_projected_object(obj: &ProjectedObj, px: i32, py: i32, tick: u32) -> Option<Color> {
    let dx = px - obj.sx;
    let dy = py - obj.sy; // 0 at ground contact, negative upward
    let s = obj.scale_q8;

    match obj.kind {
        ObjectKind::PineTree => {
            let h = sprite_height_px(ObjectKind::PineTree, s);
            let max_w = ((18 * s) >> 8).max(3);
            if dx.abs() > max_w + 4 || dy < -h || dy > 3 {
                return None;
            }
            // Cast snow shadow to the right of the trunk.
            if (-1..=2).contains(&dy) && dx >= -max_w / 2 && dx <= max_w {
                return Some(SNOW_SHADOW);
            }
            // Brown trunk at base.
            let trunk_h = (h / 5).max(2);
            let trunk_w = (max_w / 4).max(1);
            if dy >= -trunk_h && dy <= 0 && dx.abs() <= trunk_w {
                return Some(TRUNK_BROWN);
            }
            // 3 layered spruce foliage tiers with snow-dusted tops.
            if dy < -trunk_h && dy >= -h {
                let canopy_y = -dy - trunk_h; // 0 at bottom of foliage, up to canopy_h
                let canopy_h = (h - trunk_h).max(1);
                let tier_phase = (canopy_y * 3) % canopy_h;
                let base_half = ((canopy_h - canopy_y) * max_w) / canopy_h;
                let flare = ((canopy_h - tier_phase) * max_w) / (canopy_h * 4);
                let half = (base_half + flare).max(1);
                if dx.abs() <= half {
                    // Snow frosting on upper edges of each branch tier.
                    if tier_phase > (canopy_h * 7) / 10 || canopy_y > (canopy_h * 8) / 10 {
                        return Some(PINE_SNOW);
                    }
                    return Some(if dx < 0 { PINE_MID } else { PINE_DARK });
                }
            }
            None
        }
        ObjectKind::Boulder => {
            let h = sprite_height_px(ObjectKind::Boulder, s);
            let rx = ((16 * s) >> 8).max(4);
            if dx.abs() > rx + 2 || dy < -h || dy > 2 {
                return None;
            }
            if dy >= 0 && dx.abs() <= rx {
                return Some(SNOW_SHADOW);
            }
            let cy = dy + h / 2;
            let ry = (h / 2).max(2);
            let norm = (dx * dx * 100) / (rx * rx).max(1) + (cy * cy * 100) / (ry * ry).max(1);
            if norm <= 100 {
                if dy < -(h * 3) / 5 {
                    return Some(PINE_SNOW);
                }
                return Some(if dx + dy < 0 { ROCK_LIGHT } else { ROCK_DARK });
            }
            None
        }
        ObjectKind::SlalomGate => {
            let h = sprite_height_px(ObjectKind::SlalomGate, s);
            let pole_half = obj.half_w_px;
            let pole_w = ((2 * s) >> 8).max(1);
            if dy < -h || dy > 2 {
                return None;
            }
            let is_blue = (obj.flags & 2) != 0;
            let pole_col = if is_blue { EDGE_BLUE } else { EDGE_RED };
            let flag_col = if is_blue {
                Color::rgb(0x4C, 0xB8, 0xFF)
            } else {
                Color::rgb(0xFF, 0x58, 0x4C)
            };

            // Left & right twin slalom poles.
            let dl = (dx + pole_half).abs();
            let dr = (dx - pole_half).abs();
            if (dl <= pole_w || dr <= pole_w) && dy <= 0 {
                return Some(if ((-dy) / 3) & 1 == 0 {
                    pole_col
                } else {
                    SNOW_LIGHT
                });
            }
            // Fluttering triangular/rectangular gate flags near top of each pole.
            let flag_h = (h / 3).max(3);
            let flag_w = ((10 * s) >> 8).max(3);
            let flutter = if ((tick / 4) & 1) == 0 { 0 } else { 1 };
            if dy >= -h + flutter
                && dy <= -h + flag_h + flutter
                && ((dx >= -pole_half && dx <= -pole_half + flag_w)
                    || (dx <= pole_half && dx >= pole_half - flag_w))
            {
                return Some(flag_col);
            }
            None
        }
        ObjectKind::JumpRamp => {
            let h = sprite_height_px(ObjectKind::JumpRamp, s);
            let rw = obj.half_w_px;
            if dx.abs() > rw || dy < -h || dy > 1 {
                return None;
            }
            let stripe = ((dx + rw) * 5 / (rw * 2).max(1)) & 1 == 0;
            if dy == -h || dy == -h + 1 {
                return Some(Color::rgb(0xFF, 0xD2, 0x28));
            }
            Some(if stripe { EDGE_BLUE } else { SNOW_LIGHT })
        }
        ObjectKind::IcePatch => {
            let rx = obj.half_w_px;
            let ry = sprite_height_px(ObjectKind::IcePatch, s).max(2);
            if dx.abs() > rx || dy < -ry || dy > ry {
                return None;
            }
            let norm = (dx * dx * 100) / (rx * rx).max(1) + (dy * dy * 100) / (ry * ry).max(1);
            if norm <= 100 {
                let glint = ((dx - dy * 2) & 7) == 0;
                return Some(if glint { ICE_BRIGHT } else { ICE_DEEP });
            }
            None
        }
        ObjectKind::FinishArch => {
            let h = sprite_height_px(ObjectKind::FinishArch, s);
            let span = obj.half_w_px;
            let pillar_w = ((8 * s) >> 8).max(3);
            if dx.abs() > span + pillar_w || dy < -h || dy > 2 {
                return None;
            }
            // Overhead checkered alpine finish banner.
            let banner_h = (h / 3).max(5);
            if dy >= -h && dy <= -h + banner_h && dx.abs() <= span + pillar_w {
                let cell = (banner_h / 2).max(2);
                let cx = (dx + span + pillar_w) / cell;
                let cy = (dy + h) / cell;
                return Some(if ((cx + cy) & 1) == 0 {
                    EDGE_RED
                } else {
                    SNOW_LIGHT
                });
            }
            // Left and right support towers.
            if dy <= 0 && ((dx + span).abs() <= pillar_w || (dx - span).abs() <= pillar_w) {
                return Some(if ((-dy) / 4) & 1 == 0 {
                    EDGE_RED
                } else {
                    Color::rgb(0xFF, 0xD2, 0x28)
                });
            }
            None
        }
        ObjectKind::Empty => None,
    }
}

fn sample_badger_skier(
    session: &BadgerAlpineSession,
    px: i32,
    py: i32,
    skier_y: i32,
    tick: u32,
) -> Option<Color> {
    // Blink briefly while recovering from a crash.
    if session.invuln_timer() > 0 && ((tick / 3) & 1) == 1 && session.crash_timer() == 0 {
        return None;
    }

    let cx = HALF_W;
    let lean = i32::from(session.lean_q8());
    let lean_px = lean >> 5; // -8..=+8 px body lean

    // 1. Ground shadow directly below the skier (stays on the snow when jumping!).
    if (py - 170).abs() <= 4 {
        let shadow_rx = if session.is_airborne() { 11 } else { 15 };
        let sdx = px - cx;
        let sdy = py - 170;
        if sdx * sdx * 4 + sdy * sdy * 40 <= shadow_rx * shadow_rx * 4 {
            return Some(SNOW_SHADOW);
        }
    }

    // 2. Dynamic white snow spray kicking out opposite the carving direction!
    if !session.is_airborne() && session.crash_timer() == 0 && lean.abs() > 64 {
        let spray_side = if lean > 0 { -1 } else { 1 };
        let sdx = (px - (cx + spray_side * 12)).abs();
        let sdy = py - (skier_y + 2);
        if sdx <= 10 && (-10..=4).contains(&sdy) {
            let h = ((px * 31 + py * 17 + (tick as i32) * 13) & 15) as u32;
            if h < 4 && (sdx + sdy.abs()) <= 11 {
                return Some(Color::rgb(0xFF, 0xFF, 0xFF));
            }
        }
    }

    // 3. Crash tumble pose.
    if session.crash_timer() > 0 {
        let dx = px - cx;
        let dy = py - (skier_y - 6);
        if dx * dx + dy * dy <= 144 {
            let spin = ((dx + dy + (tick as i32) * 3) & 7) < 4;
            return Some(if spin {
                Color::rgb(0xF6, 0xF8, 0xFC)
            } else {
                Color::rgb(0x22, 0x28, 0x36)
            });
        }
        return None;
    }

    let tuck = session.is_tucking();
    let crouch = if tuck { 5 } else { 0 };
    let dx = px - cx;
    let dy = py - skier_y;

    // 4. Twin carving skis (angled with lean, tipped up when airborne).
    let ski_top = -4;
    let ski_bot = if session.is_airborne() { 6 } else { 10 };
    if dy >= ski_top && dy <= ski_bot {
        let ski_shift = (dy * lean_px) / 10;
        let left_ski = -5 + ski_shift;
        let right_ski = 5 + ski_shift;
        if (dx - left_ski).abs() <= 1 || (dx - right_ski).abs() <= 1 {
            return Some(if dy <= ski_top + 2 {
                ACCENT_GOLD
            } else {
                Color::rgb(0x1C, 0x24, 0x34)
            });
        }
    }

    // 5. Ski boots & dark racing pants.
    let body_dx = dx - (lean_px * (-dy).max(0)) / 22;
    if dy >= -11 + crouch && dy <= -1 && (1..=5).contains(&body_dx.abs()) {
        return Some(Color::rgb(0x1E, 0x28, 0x42));
    }

    // 6. Red & gold alpine racing jacket torso.
    let torso_top = -22 + crouch;
    let torso_bot = -10 + crouch;
    if dy >= torso_top && dy <= torso_bot {
        let half_w = if tuck { 8 } else { 7 };
        if body_dx.abs() <= half_w {
            if body_dx.abs() <= 2 {
                return Some(Color::rgb(0xF6, 0xF8, 0xFC)); // white racing bib
            }
            if dy == torso_top + 2 || dy == torso_bot - 1 {
                return Some(ACCENT_GOLD);
            }
            return Some(EDGE_RED);
        }
        // Ski poles extending outward from arms.
        if (body_dx.abs() == half_w + 3 || body_dx.abs() == half_w + 4) && dy >= torso_top + 3 {
            return Some(Color::rgb(0xC8, 0xD4, 0xE4));
        }
    }

    // 7. Badger skier helmet & iconic black-and-white badger stripes!
    let head_cy = -27 + crouch;
    let hdx = body_dx;
    let hdy = dy - head_cy;
    if hdx * hdx + hdy * hdy <= 42 {
        // White center blaze with dark charcoal badger eye stripes.
        if hdx.abs() <= 2 {
            return Some(Color::rgb(0xF6, 0xF8, 0xFC));
        }
        if hdx.abs() <= 5 {
            return Some(Color::rgb(0x20, 0x26, 0x34));
        }
        return Some(Color::rgb(0xE8, 0xEE, 0xF6));
    }
    // Cute rounded badger ears peeking above helmet.
    if (-8..=-5).contains(&hdy) && (hdx.abs() == 4 || hdx.abs() == 5) {
        return Some(Color::rgb(0xF6, 0xF8, 0xFC));
    }

    None
}
