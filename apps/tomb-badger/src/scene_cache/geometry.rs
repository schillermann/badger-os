//! Nearest-first flat-shaded temple chamber floor, wall, pit, and ledge riser geometry
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use crate::camera::{Camera, FaceMaterial, FAR_Z_Q8};
use crate::chamber::{ChamberSpec, CELL_PIT, CELL_WALL, GRID_D, GRID_W, STEP_Y_Q8};
use crate::engine::TombBadgerSession;
use crate::math::{Vec3, Q8_ONE};

use super::{SceneCache, MAX_SCENE_TRIS};

/// World-space XZ bounds of a single `1×1` temple grid cell in Q8 units.
#[derive(Clone, Copy)]
struct CellBounds {
    x0: i32,
    x1: i32,
    z0: i32,
    z1: i32,
}

impl CellBounds {
    #[inline]
    const fn from_grid(gx: i32, gz: i32) -> Self {
        let x0 = gx * Q8_ONE;
        let z0 = gz * Q8_ONE;
        Self {
            x0,
            x1: x0 + Q8_ONE,
            z0,
            z1: z0 + Q8_ONE,
        }
    }
}

/// Visible temple chamber block geometry ordered nearest-first around the adventurer so nearby
/// platforms always fit within [`MAX_SCENE_TRIS`].
#[derive(Clone, Copy)]
pub(crate) struct TempleGeometry<'a> {
    player_gx: i32,
    player_gz: i32,
    spec: &'a ChamberSpec,
}

impl<'a> TempleGeometry<'a> {
    pub(crate) fn from_session(session: &TombBadgerSession, spec: &'a ChamberSpec) -> Self {
        Self {
            player_gx: (session.player_x_q8() >> 8).clamp(0, (GRID_W - 1) as i32),
            player_gz: (session.player_z_q8() >> 8).clamp(0, (GRID_D - 1) as i32),
            spec,
        }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        // Project concentric Manhattan rings `dist = 0..=6` around the player.
        for ring in 0..=6i32 {
            if cache.tri_count() >= MAX_SCENE_TRIS - 2 {
                break;
            }
            for dz in -ring..=ring {
                let rem = ring - dz.abs();
                let dx_opts = if rem == 0 { [0, 99] } else { [-rem, rem] };
                for dx in dx_opts {
                    if dx == 99 {
                        continue;
                    }
                    let gx = self.player_gx + dx;
                    let gz = self.player_gz + dz;
                    if gx < 0 || gz < 0 || gx >= GRID_W as i32 || gz >= GRID_D as i32 {
                        continue;
                    }
                    ChamberCell::new(self.spec, gx, gz).project_onto(cam, cache);
                }
            }
        }
    }
}

/// Single chamber grid cell capable of projecting its exposed wall, pit, or floor/riser faces.
#[derive(Clone, Copy)]
struct ChamberCell<'a> {
    spec: &'a ChamberSpec,
    gx: i32,
    gz: i32,
}

impl<'a> ChamberCell<'a> {
    #[inline]
    const fn new(spec: &'a ChamberSpec, gx: i32, gz: i32) -> Self {
        Self { spec, gx, gz }
    }

    fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let bounds = CellBounds::from_grid(self.gx, self.gz);

        // Quick frustum-behind check for cell center.
        let center_cam =
            cam.world_to_cam(Vec3::new(bounds.x0 + 128, STEP_Y_Q8 * 2, bounds.z0 + 128));
        if center_cam.z < -260 || center_cam.z > FAR_Z_Q8 {
            return;
        }

        let cell = self.spec.cell(self.gx, self.gz);
        if cell == CELL_WALL {
            self.project_wall(cam, cache, bounds);
        } else if cell == CELL_PIT {
            self.project_pit(cam, cache, bounds);
        } else {
            self.project_floor_and_risers(cam, cache, bounds, cell);
        }
    }

    fn project_wall(self, cam: &Camera, cache: &mut SceneCache, b: CellBounds) {
        let wall_rgb = self.spec.palette.wall;
        // Project only faces of a solid wall that border a non-wall walkable/pit cell!
        let y_bot = 0;
        let y_top = STEP_Y_Q8 * 5;
        // South face (-Z)
        if self.spec.cell(self.gx, self.gz - 1) < CELL_WALL {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x0, y_bot, b.z0),
                    Vec3::new(b.x1, y_bot, b.z0),
                    Vec3::new(b.x1, y_top, b.z0),
                    Vec3::new(b.x0, y_top, b.z0),
                ],
                FaceMaterial::one_sided(wall_rgb, 225),
            );
        }
        // North face (+Z)
        if self.spec.cell(self.gx, self.gz + 1) < CELL_WALL {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x1, y_bot, b.z1),
                    Vec3::new(b.x0, y_bot, b.z1),
                    Vec3::new(b.x0, y_top, b.z1),
                    Vec3::new(b.x1, y_top, b.z1),
                ],
                FaceMaterial::one_sided(wall_rgb, 210),
            );
        }
        // West face (-X)
        if self.spec.cell(self.gx - 1, self.gz) < CELL_WALL {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x0, y_bot, b.z1),
                    Vec3::new(b.x0, y_bot, b.z0),
                    Vec3::new(b.x0, y_top, b.z0),
                    Vec3::new(b.x0, y_top, b.z1),
                ],
                FaceMaterial::one_sided(wall_rgb, 185),
            );
        }
        // East face (+X)
        if self.spec.cell(self.gx + 1, self.gz) < CELL_WALL {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x1, y_bot, b.z0),
                    Vec3::new(b.x1, y_bot, b.z1),
                    Vec3::new(b.x1, y_top, b.z1),
                    Vec3::new(b.x1, y_top, b.z0),
                ],
                FaceMaterial::one_sided(wall_rgb, 195),
            );
        }
    }

    fn project_pit(self, cam: &Camera, cache: &mut SceneCache, b: CellBounds) {
        // Deep pit glow floor at y = -96.
        let y = -96;
        cam.project_quad(
            cache,
            [
                Vec3::new(b.x0, y, b.z0),
                Vec3::new(b.x1, y, b.z0),
                Vec3::new(b.x1, y, b.z1),
                Vec3::new(b.x0, y, b.z1),
            ],
            FaceMaterial::one_sided(self.spec.palette.pit, 245),
        );
    }

    fn project_floor_and_risers(
        self,
        cam: &Camera,
        cache: &mut SceneCache,
        b: CellBounds,
        cell: u8,
    ) {
        let pal = self.spec.palette;
        // Walkable stone floor block with subtle alternating checkerboard for crisp 3D depth cues!
        let top_y = (cell as i32) * STEP_Y_Q8;
        let floor_rgb = if ((self.gx + self.gz) & 1) == 0 {
            pal.floor_a
        } else {
            pal.floor_b
        };
        let top_shade = 235 + (cell as i32) * 8;
        cam.project_quad(
            cache,
            [
                Vec3::new(b.x0, top_y, b.z0),
                Vec3::new(b.x1, top_y, b.z0),
                Vec3::new(b.x1, top_y, b.z1),
                Vec3::new(b.x0, top_y, b.z1),
            ],
            FaceMaterial::one_sided(floor_rgb, top_shade),
        );

        // Project exposed vertical step/ledge risers wherever an adjacent cell is lower!
        let sy = self.neighbor_floor_y(self.gx, self.gz - 1, top_y);
        if sy < top_y {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x0, sy, b.z0),
                    Vec3::new(b.x1, sy, b.z0),
                    Vec3::new(b.x1, top_y, b.z0),
                    Vec3::new(b.x0, top_y, b.z0),
                ],
                FaceMaterial::one_sided(pal.trim, 210),
            );
        }
        let ny = self.neighbor_floor_y(self.gx, self.gz + 1, top_y);
        if ny < top_y {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x1, ny, b.z1),
                    Vec3::new(b.x0, ny, b.z1),
                    Vec3::new(b.x0, top_y, b.z1),
                    Vec3::new(b.x1, top_y, b.z1),
                ],
                FaceMaterial::one_sided(pal.trim, 195),
            );
        }
        let wy = self.neighbor_floor_y(self.gx - 1, self.gz, top_y);
        if wy < top_y {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x0, wy, b.z1),
                    Vec3::new(b.x0, wy, b.z0),
                    Vec3::new(b.x0, top_y, b.z0),
                    Vec3::new(b.x0, top_y, b.z1),
                ],
                FaceMaterial::one_sided(pal.trim, 175),
            );
        }
        let ey = self.neighbor_floor_y(self.gx + 1, self.gz, top_y);
        if ey < top_y {
            cam.project_quad(
                cache,
                [
                    Vec3::new(b.x1, ey, b.z0),
                    Vec3::new(b.x1, ey, b.z1),
                    Vec3::new(b.x1, top_y, b.z1),
                    Vec3::new(b.x1, top_y, b.z0),
                ],
                FaceMaterial::one_sided(pal.trim, 185),
            );
        }
    }

    #[inline]
    fn neighbor_floor_y(self, nx: i32, nz: i32, top_y: i32) -> i32 {
        let nc = self.spec.cell(nx, nz);
        if nc == CELL_PIT {
            -96
        } else if nc >= CELL_WALL {
            top_y
        } else {
            (nc as i32) * STEP_Y_Q8
        }
    }
}
