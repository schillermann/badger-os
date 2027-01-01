//! Depth-sorted 3D billboard props (pines, boulders, slalom gates, ramps, ice, finish arch).

use badger_compositor::Color;

use crate::course::{CourseObject, ObjectKind, DRAW_DISTANCE_M, MAX_OBJECTS};
use crate::math::Q8_ONE;

use super::{ScanlineView, EDGE_BLUE, EDGE_RED, HALF_W, SNOW_LIGHT, SNOW_SHADOW, Z_PROJ_NUM};

const ICE_BRIGHT: Color = Color::rgb(0x9C, 0xEC, 0xFF);
const ICE_DEEP: Color = Color::rgb(0x46, 0xB8, 0xEC);

const PINE_DARK: Color = Color::rgb(0x14, 0x44, 0x28);
const PINE_MID: Color = Color::rgb(0x1E, 0x64, 0x38);
const PINE_SNOW: Color = Color::rgb(0xEE, 0xF6, 0xFF);
const TRUNK_BROWN: Color = Color::rgb(0x5A, 0x36, 0x1E);

const ROCK_DARK: Color = Color::rgb(0x4A, 0x54, 0x66);
const ROCK_LIGHT: Color = Color::rgb(0x7C, 0x88, 0x9E);

/// Depth-sorted set of course props whose vertical bounds intersect a single scanline.
pub(super) struct ScanlineProps {
    items: [ProjectedProp; MAX_OBJECTS],
    count: usize,
}

impl ScanlineProps {
    pub(super) fn for_scanline(objects: &[CourseObject; MAX_OBJECTS], view: ScanlineView) -> Self {
        let mut items = [ProjectedProp::EMPTY; MAX_OBJECTS];
        let mut count = 0usize;

        for obj in objects {
            if !obj.is_active() {
                continue;
            }
            let rel_z = obj.z_q8 - view.player_z;
            if !(3 * Q8_ONE..=DRAW_DISTANCE_M * Q8_ONE).contains(&rel_z) {
                continue;
            }
            let dy = Z_PROJ_NUM / rel_z;
            if dy < 2 {
                continue;
            }
            let sy = view.horizon_base + dy;
            let scale_q8 = ((dy * Q8_ONE) / 48).clamp(18, 860);
            let h_px = ProjectedProp::height_px(obj.kind, scale_q8);
            if view.py < sy - h_px - 2 || view.py > sy + 6 {
                continue;
            }

            let z_m = rel_z >> 8;
            let curve_shift = (view.cur_curve * z_m * z_m) >> 13;
            let sx = HALF_W + (((i32::from(obj.x_q8) - view.player_x) * dy) / 260) + curve_shift;
            let half_w_px = ((i32::from(obj.half_w_q8) * dy) / 260).max(4);

            items[count] = ProjectedProp {
                kind: obj.kind,
                sx,
                sy,
                scale_q8,
                half_w_px,
                flags: obj.flags,
                rel_z_q8: rel_z,
            };
            count += 1;
        }

        // Depth-sort intersecting objects near-to-far (frontmost first for early-exit sampling).
        for i in 1..count {
            let key = items[i];
            let mut j = i;
            while j > 0 && items[j - 1].rel_z_q8 > key.rel_z_q8 {
                items[j] = items[j - 1];
                j -= 1;
            }
            items[j] = key;
        }

        Self { items, count }
    }

    pub(super) fn sample(&self, px: i32, py: i32, tick: u32) -> Option<Color> {
        for prop in &self.items[..self.count] {
            if let Some(c) = prop.sample(px, py, tick) {
                return Some(c);
            }
        }
        None
    }
}

/// Screen-space projected 3D slope prop ready for per-pixel sampling.
#[derive(Clone, Copy)]
struct ProjectedProp {
    kind: ObjectKind,
    sx: i32,
    sy: i32,
    scale_q8: i32,
    half_w_px: i32,
    flags: u8,
    rel_z_q8: i32,
}

impl ProjectedProp {
    const EMPTY: Self = Self {
        kind: ObjectKind::Empty,
        sx: 0,
        sy: 0,
        scale_q8: 0,
        half_w_px: 0,
        flags: 0,
        rel_z_q8: 0,
    };

    const fn height_px(kind: ObjectKind, scale_q8: i32) -> i32 {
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

    fn sample(&self, px: i32, py: i32, tick: u32) -> Option<Color> {
        let dx = px - self.sx;
        let dy = py - self.sy; // 0 at ground contact, negative upward

        match self.kind {
            ObjectKind::PineTree => self.sample_pine_tree(dx, dy),
            ObjectKind::Boulder => self.sample_boulder(dx, dy),
            ObjectKind::SlalomGate => self.sample_slalom_gate(dx, dy, tick),
            ObjectKind::JumpRamp => self.sample_jump_ramp(dx, dy),
            ObjectKind::IcePatch => self.sample_ice_patch(dx, dy),
            ObjectKind::FinishArch => self.sample_finish_arch(dx, dy),
            ObjectKind::Empty => None,
        }
    }

    fn sample_pine_tree(&self, dx: i32, dy: i32) -> Option<Color> {
        let h = Self::height_px(ObjectKind::PineTree, self.scale_q8);
        let max_w = ((18 * self.scale_q8) >> 8).max(3);
        if dx.abs() > max_w + 4 || dy < -h || dy > 3 {
            return None;
        }
        // Cast snow shadow to the right of the trunk.
        if (-1..=2).contains(&dy) && (-max_w / 2..=max_w).contains(&dx) {
            return Some(SNOW_SHADOW);
        }
        // Brown trunk at base.
        let trunk_h = (h / 5).max(2);
        let trunk_w = (max_w / 4).max(1);
        if (-trunk_h..=0).contains(&dy) && dx.abs() <= trunk_w {
            return Some(TRUNK_BROWN);
        }
        // 3 layered spruce foliage tiers with snow-dusted tops.
        if (-h..-trunk_h).contains(&dy) {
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

    fn sample_boulder(&self, dx: i32, dy: i32) -> Option<Color> {
        let h = Self::height_px(ObjectKind::Boulder, self.scale_q8);
        let rx = ((16 * self.scale_q8) >> 8).max(4);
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

    fn sample_slalom_gate(&self, dx: i32, dy: i32, tick: u32) -> Option<Color> {
        let h = Self::height_px(ObjectKind::SlalomGate, self.scale_q8);
        let pole_half = self.half_w_px;
        let pole_w = ((2 * self.scale_q8) >> 8).max(1);
        if dy < -h || dy > 2 {
            return None;
        }
        let is_blue = (self.flags & 2) != 0;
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
        let flag_w = ((10 * self.scale_q8) >> 8).max(3);
        let flutter = if ((tick / 4) & 1) == 0 { 0 } else { 1 };
        if (-h + flutter..=-h + flag_h + flutter).contains(&dy)
            && ((-pole_half..=-pole_half + flag_w).contains(&dx)
                || (pole_half - flag_w..=pole_half).contains(&dx))
        {
            return Some(flag_col);
        }
        None
    }

    fn sample_jump_ramp(&self, dx: i32, dy: i32) -> Option<Color> {
        let h = Self::height_px(ObjectKind::JumpRamp, self.scale_q8);
        let rw = self.half_w_px;
        if dx.abs() > rw || dy < -h || dy > 1 {
            return None;
        }
        let stripe = ((dx + rw) * 5 / (rw * 2).max(1)) & 1 == 0;
        if dy == -h || dy == -h + 1 {
            return Some(Color::rgb(0xFF, 0xD2, 0x28));
        }
        Some(if stripe { EDGE_BLUE } else { SNOW_LIGHT })
    }

    fn sample_ice_patch(&self, dx: i32, dy: i32) -> Option<Color> {
        let rx = self.half_w_px;
        let ry = Self::height_px(ObjectKind::IcePatch, self.scale_q8).max(2);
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

    fn sample_finish_arch(&self, dx: i32, dy: i32) -> Option<Color> {
        let h = Self::height_px(ObjectKind::FinishArch, self.scale_q8);
        let span = self.half_w_px;
        let pillar_w = ((8 * self.scale_q8) >> 8).max(3);
        if dx.abs() > span + pillar_w || dy < -h || dy > 2 {
            return None;
        }
        // Overhead checkered alpine finish banner.
        let banner_h = (h / 3).max(5);
        if (-h..=-h + banner_h).contains(&dy) && dx.abs() <= span + pillar_w {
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
}
