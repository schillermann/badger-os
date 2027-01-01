//! Alpine sky gradient, parallax snow-capped peaks, and 3D curved snow slope value objects.

use badger_compositor::Color;

use crate::course::{CourseId, PISTE_HALF_WIDTH_Q8};
use crate::engine::BadgerAlpineSession;

use super::{EDGE_BLUE, EDGE_RED, HALF_W, SNOW_LIGHT, Z_PROJ_NUM};

const SNOW_MID: Color = Color::rgb(0xE2, 0xEE, 0xFC);
const SNOW_OFF_LIGHT: Color = Color::rgb(0xC2, 0xD8, 0xF2);
const SNOW_OFF_DARK: Color = Color::rgb(0xAE, 0xC6, 0xE6);
const TRACK_GROOVE: Color = Color::rgb(0xB8, 0xCE, 0xEA);

/// Parallax snow-capped mountain ranges, alpine sun, and vertical sky gradient above the horizon.
pub(super) struct AlpineSky {
    course: CourseId,
    player_x: i32,
    cur_curve: i32,
}

impl AlpineSky {
    pub(super) const fn new(course: CourseId, player_x: i32, cur_curve: i32) -> Self {
        Self {
            course,
            player_x,
            cur_curve,
        }
    }

    pub(super) fn sample(&self, px: i32, py: i32, horiz_y: i32) -> Color {
        let (sky_top, sky_mid, sky_bot) = self.course.sky_colors();

        // Parallax mountain range #1 (nearer, bold snow-capped alpine peaks).
        let scroll_near = (self.player_x >> 4) + (self.cur_curve >> 2);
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
}

/// Perspective-projected 3D snow piste with corduroy lines, red/blue edges, off-piste powder,
/// and twin fresh ski carve tracks.
pub(super) struct SnowSlope<'a> {
    session: &'a BadgerAlpineSession,
    cur_curve: i32,
}

impl<'a> SnowSlope<'a> {
    pub(super) const fn new(session: &'a BadgerAlpineSession, cur_curve: i32) -> Self {
        Self { session, cur_curve }
    }

    pub(super) fn sample(&self, px: i32, py: i32, horiz_y: i32) -> Color {
        let dy = (py - horiz_y).max(1);
        let rel_z_q8 = Z_PROJ_NUM / dy;
        let world_z_m = (self.session.player_z_q8() + rel_z_q8) >> 8;
        let rel_z_m = rel_z_q8 >> 8;

        // Curved 3D piste centerline in screen pixels.
        let curve_shift = (self.cur_curve * rel_z_m * rel_z_m) >> 13;
        let road_cx = HALF_W - ((self.session.player_x_q8() * dy) / 260) + curve_shift;
        let piste_half_px = ((PISTE_HALF_WIDTH_Q8 * dy) / 260).max(8);
        let dist_from_center = (px - road_cx).abs();

        // Alternating 8-meter corduroy snow bands for visceral downhill speed sensation.
        let band_alt = ((world_z_m >> 3) & 1) == 0;

        // Twin fresh ski carve tracks in the foreground behind the skier.
        if py >= 168 && !self.session.is_airborne() {
            let trail_idx = ((py - 168) / 4).min(7) as usize;
            let trail_x = i32::from(self.session.skier_trail()[trail_idx]);
            let track_cx = HALF_W + (((trail_x - self.session.player_x_q8()) * dy) / 260);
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
        } else if band_alt {
            // Deep off-piste powder outside the groomed piste edges.
            SNOW_OFF_LIGHT
        } else {
            SNOW_OFF_DARK
        }
    }
}
