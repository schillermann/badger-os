//! Perspective 3D camera, near-plane clipping, and flat-shaded triangle projection for
//! Tomb Badger (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use crate::chamber::CELL_WALL;
use crate::engine::TombBadgerSession;
use crate::math::{cos_q8, shade_and_fog_rgb565, sin_q8, Vec3, SURFACE_HEIGHT, SURFACE_WIDTH};
use crate::scene_cache::{SceneCache, ScreenTri, MAX_SCENE_TRIS};

/// Near clipping plane depth in camera Q8 units (`0.35` blocks).
const NEAR_Z_Q8: i32 = 90;
/// Far visibility culling distance in camera Q8 units (`7.5` blocks).
pub(crate) const FAR_Z_Q8: i32 = 1_920;
/// Horizontal & vertical perspective focal scale for `320×180`.
const FOV_SCALE: i32 = 195;
const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;
const HALF_H: i32 = (SURFACE_HEIGHT / 2) as i32;

/// Camera downward pitch (`~14°`) in Q8 (`sin ≈ 62`, `cos ≈ 248`).
const CAM_PITCH_SIN_Q8: i32 = 62;
const CAM_PITCH_COS_Q8: i32 = 248;

/// Flat-shaded surface material parameters for a projected world triangle or quad.
#[derive(Clone, Copy)]
pub(crate) struct FaceMaterial {
    base_rgb: (u8, u8, u8),
    shade_q8: i32,
    two_sided: bool,
}

impl FaceMaterial {
    /// One-sided backface-culled flat surface.
    #[inline]
    pub(crate) const fn one_sided(base_rgb: (u8, u8, u8), shade_q8: i32) -> Self {
        Self {
            base_rgb,
            shade_q8,
            two_sided: false,
        }
    }

    /// Two-sided flat surface (skips 2D backface culling).
    #[inline]
    pub(crate) const fn two_sided(base_rgb: (u8, u8, u8), shade_q8: i32) -> Self {
        Self {
            base_rgb,
            shade_q8,
            two_sided: true,
        }
    }
}

/// Directed camera-space triangle edge crossing the near clipping plane (`z = NEAR_Z_Q8`).
#[derive(Clone, Copy)]
struct NearClipEdge {
    inside: Vec3,
    outside: Vec3,
}

impl NearClipEdge {
    #[inline]
    const fn new(inside: Vec3, outside: Vec3) -> Self {
        Self { inside, outside }
    }

    #[inline]
    const fn intersection(self) -> Vec3 {
        let denom = self.inside.z - self.outside.z;
        if denom == 0 {
            return Vec3::new(self.inside.x, self.inside.y, NEAR_Z_Q8);
        }
        let num = self.inside.z - NEAR_Z_Q8;
        let x = self.inside.x + ((self.outside.x - self.inside.x) * num) / denom;
        let y = self.inside.y + ((self.outside.y - self.inside.y) * num) / denom;
        Vec3::new(x, y, NEAR_Z_Q8)
    }
}

/// Camera transform parameters for projecting world vertices into screen-space triangles.
#[derive(Clone, Copy)]
pub(crate) struct Camera {
    pos: Vec3,
    sin_yaw: i32,
    cos_yaw: i32,
    fog: (u8, u8, u8),
    flicker_q8: i32,
}

impl Camera {
    /// Builds the trailing 3rd-person camera behind and above the adventurer in `session`.
    pub(crate) fn from_session(session: &TombBadgerSession) -> Self {
        let spec = session.chamber().spec();
        let yaw = session.player_yaw();
        let sin_y = sin_q8(yaw);
        let cos_y = cos_q8(yaw);

        // Pull camera slightly closer if a solid temple wall sits directly behind the player.
        let mut back_dist = 420;
        for step in [420, 320, 220] {
            let tx = session.player_x_q8() - ((sin_y * step) >> 8);
            let tz = session.player_z_q8() - ((cos_y * step) >> 8);
            let gx = tx >> 8;
            let gz = tz >> 8;
            if spec.cell(gx, gz) < CELL_WALL {
                back_dist = step;
                break;
            }
            back_dist = 180;
        }

        let cam_x = session.player_x_q8() - ((sin_y * back_dist) >> 8);
        let cam_z = session.player_z_q8() - ((cos_y * back_dist) >> 8);
        let cam_y = session.player_y_q8() + 250;

        // Subtle warm torch flicker wave (`-12..=+12` in Q8).
        let flick = sin_q8((session.tick().wrapping_mul(11)) as u8) >> 4;

        Self {
            pos: Vec3::new(cam_x, cam_y, cam_z),
            sin_yaw: sin_y,
            cos_yaw: cos_y,
            fog: spec.palette.fog,
            flicker_q8: flick,
        }
    }

    /// Transforms a world-space Q8 coordinate into pitched camera space.
    #[inline]
    pub(crate) fn world_to_cam(&self, w: Vec3) -> Vec3 {
        let dx = w.x - self.pos.x;
        let dy = w.y - self.pos.y;
        let dz = w.z - self.pos.z;

        let rx = (dx * self.cos_yaw - dz * self.sin_yaw) >> 8;
        let rz = (dx * self.sin_yaw + dz * self.cos_yaw) >> 8;

        let cy = (dy * CAM_PITCH_COS_Q8 + rz * CAM_PITCH_SIN_Q8) >> 8;
        let cz = (-dy * CAM_PITCH_SIN_Q8 + rz * CAM_PITCH_COS_Q8) >> 8;
        Vec3::new(rx, cy, cz)
    }

    #[inline]
    fn project_point(&self, c: Vec3) -> (i32, i32, u16) {
        let z = c.z.max(NEAR_Z_Q8);
        let sx = HALF_W + (c.x * FOV_SCALE) / z;
        let sy = HALF_H - (c.y * FOV_SCALE) / z;
        (sx, sy, z.min(65_535) as u16)
    }

    /// Clips a world triangle against the near plane, culls backfaces, and appends 0..=2 sorted
    /// [`ScreenTri`]s to `cache`.
    pub(crate) fn project_tri(
        &self,
        cache: &mut SceneCache,
        verts: [Vec3; 3],
        material: FaceMaterial,
    ) {
        if cache.tri_count() >= MAX_SCENE_TRIS {
            return;
        }
        let c0 = self.world_to_cam(verts[0]);
        let c1 = self.world_to_cam(verts[1]);
        let c2 = self.world_to_cam(verts[2]);

        // Quick far-plane reject.
        if c0.z > FAR_Z_Q8 && c1.z > FAR_Z_Q8 && c2.z > FAR_Z_Q8 {
            return;
        }

        let in0 = c0.z >= NEAR_Z_Q8;
        let in1 = c1.z >= NEAR_Z_Q8;
        let in2 = c2.z >= NEAR_Z_Q8;
        let inside_count = (in0 as u8) + (in1 as u8) + (in2 as u8);
        if inside_count == 0 {
            return;
        }

        // Compute distance fog once per triangle from average camera Z.
        let avg_z = ((c0.z + c1.z + c2.z) / 3).max(NEAR_Z_Q8);
        let fog_q8 = ((avg_z - 520).max(0) * 256) / (FAR_Z_Q8 - 520);
        let color565 = shade_and_fog_rgb565(
            material.base_rgb,
            material.shade_q8 + self.flicker_q8,
            self.fog,
            fog_q8,
        );

        match inside_count {
            3 => self.push_cam_tri(cache, [c0, c1, c2], color565, material.two_sided),
            1 => {
                let (a, b, c) = if in0 {
                    (c0, c1, c2)
                } else if in1 {
                    (c1, c2, c0)
                } else {
                    (c2, c0, c1)
                };
                let ab = NearClipEdge::new(a, b).intersection();
                let ac = NearClipEdge::new(a, c).intersection();
                self.push_cam_tri(cache, [a, ab, ac], color565, material.two_sided);
            }
            2 => {
                let (a, b, c) = if !in0 {
                    (c1, c2, c0)
                } else if !in1 {
                    (c2, c0, c1)
                } else {
                    (c0, c1, c2)
                };
                let ac = NearClipEdge::new(a, c).intersection();
                let bc = NearClipEdge::new(b, c).intersection();
                self.push_cam_tri(cache, [a, b, bc], color565, material.two_sided);
                self.push_cam_tri(cache, [a, bc, ac], color565, material.two_sided);
            }
            _ => {}
        }
    }

    /// Projects a convex quad `(v0, v1, v2, v3)` in CCW order as two flat-shaded triangles.
    pub(crate) fn project_quad(
        &self,
        cache: &mut SceneCache,
        verts: [Vec3; 4],
        material: FaceMaterial,
    ) {
        self.project_tri(cache, [verts[0], verts[1], verts[2]], material);
        self.project_tri(cache, [verts[0], verts[2], verts[3]], material);
    }

    fn push_cam_tri(
        &self,
        cache: &mut SceneCache,
        verts: [Vec3; 3],
        color565: u16,
        two_sided: bool,
    ) {
        let (mut x0, mut y0, mut z0) = self.project_point(verts[0]);
        let (mut x1, mut y1, mut z1) = self.project_point(verts[1]);
        let (mut x2, mut y2, mut z2) = self.project_point(verts[2]);

        // Frustum reject outside screen bounds.
        let min_x = x0.min(x1).min(x2);
        let max_x = x0.max(x1).max(x2);
        let min_y = y0.min(y1).min(y2);
        let max_y = y0.max(y1).max(y2);
        if max_x < 0 || min_x >= SURFACE_WIDTH as i32 || max_y < 0 || min_y >= SURFACE_HEIGHT as i32
        {
            return;
        }

        // 2D backface culling (CCW front faces have negative signed area when Y points down).
        let cross = (x1 - x0) * (y2 - y0) - (y1 - y0) * (x2 - x0);
        if cross == 0 || (!two_sided && cross > 0) {
            return;
        }

        // Sort vertices by screen Y ascending: y0 <= y1 <= y2.
        if y0 > y1 {
            core::mem::swap(&mut x0, &mut x1);
            core::mem::swap(&mut y0, &mut y1);
            core::mem::swap(&mut z0, &mut z1);
        }
        if y1 > y2 {
            core::mem::swap(&mut x1, &mut x2);
            core::mem::swap(&mut y1, &mut y2);
            core::mem::swap(&mut z1, &mut z2);
        }
        if y0 > y1 {
            core::mem::swap(&mut x0, &mut x1);
            core::mem::swap(&mut y0, &mut y1);
            core::mem::swap(&mut z0, &mut z1);
        }

        // Clamp Y into `0..=179` and X into `i16` safe range.
        let cy0 = y0.clamp(0, (SURFACE_HEIGHT - 1) as i32) as u8;
        let cy1 = y1.clamp(0, (SURFACE_HEIGHT - 1) as i32) as u8;
        let cy2 = y2.clamp(0, (SURFACE_HEIGHT - 1) as i32) as u8;
        if cy0 == cy2 {
            return;
        }

        cache.push_tri(ScreenTri::new(
            [
                x0.clamp(-2048, 2048) as i16,
                x1.clamp(-2048, 2048) as i16,
                x2.clamp(-2048, 2048) as i16,
            ],
            [z0, z1, z2],
            [cy0, cy1, cy2],
            color565,
        ));
    }
}
