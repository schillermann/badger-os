//! Pre-projected flat-shaded 3D scene cache rebuilt once per simulation tick
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

mod geometry;
mod props;

use crate::camera::{Camera, FaceMaterial};
use crate::chamber::ChamberPalette;
use crate::engine::TombBadgerSession;
use crate::math::Vec3;

use geometry::TempleGeometry;
use props::{
    BadgerAdventurer, ChamberGuardians, ChamberLevers, ChamberRelics, ChamberTorches, ExitGate,
    RelicSpark,
};

/// Maximum pre-projected screen-space triangles cached per frame (`176 × 18 B = 3,168 B`).
pub const MAX_SCENE_TRIS: usize = 176;

/// Compact 18-byte projected flat-shaded triangle, pre-sorted so `y0 <= y1 <= y2`.
#[derive(Clone, Copy, Debug)]
pub struct ScreenTri {
    pub x0: i16,
    pub x1: i16,
    pub x2: i16,
    pub z0: u16,
    pub z1: u16,
    pub z2: u16,
    pub color565: u16,
    pub y0: u8,
    pub y1: u8,
    pub y2: u8,
    _pad: u8,
}

impl ScreenTri {
    /// Empty placeholder triangle.
    pub const EMPTY: Self = Self {
        x0: 0,
        x1: 0,
        x2: 0,
        z0: 0,
        z1: 0,
        z2: 0,
        color565: 0,
        y0: 255,
        y1: 255,
        y2: 255,
        _pad: 0,
    };

    /// Code-free primary constructor for a pre-sorted screen triangle.
    #[inline]
    pub(crate) const fn new(x: [i16; 3], z: [u16; 3], y: [u8; 3], color565: u16) -> Self {
        Self {
            x0: x[0],
            x1: x[1],
            x2: x[2],
            z0: z[0],
            z1: z[1],
            z2: z[2],
            color565,
            y0: y[0],
            y1: y[1],
            y2: y[2],
            _pad: 0,
        }
    }
}

/// Pre-projected 3D scene cache rebuilt once per simulation tick so `sample_row(&self)` performs
/// zero 3D matrix transforms or clipping on the hot scanline path.
#[derive(Clone, Copy, Debug)]
pub struct SceneCache {
    tris: [ScreenTri; MAX_SCENE_TRIS],
    tri_count: u16,
    sky_top: (u8, u8, u8),
    fog: (u8, u8, u8),
}

impl SceneCache {
    /// Empty scene cache.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            tris: [ScreenTri::EMPTY; MAX_SCENE_TRIS],
            tri_count: 0,
            sky_top: (0x10, 0x14, 0x24),
            fog: (0x1E, 0x1B, 0x26),
        }
    }

    /// Rebuilds the pre-projected flat-shaded 3D scene cache for `session`.
    #[must_use]
    pub fn rebuild_from(session: &TombBadgerSession) -> Self {
        let spec = session.chamber().spec();
        let mut cache = Self::empty();
        cache.reset(spec.palette);
        let cam = Camera::from_session(session);

        // 1. Articulated low-poly 3D Badger adventurer + ground shadow (highest priority).
        if let Some(adventurer) = BadgerAdventurer::from_session(session) {
            adventurer.project_onto(&cam, &mut cache);
        }

        // 2. Interactive props: Exit Gate, Levers, Golden Relics, Torches, Guardians, Relic Spark.
        ExitGate::from_session(session, spec).project_onto(&cam, &mut cache);
        ChamberLevers::new(session, spec).project_onto(&cam, &mut cache);
        ChamberRelics::new(session, spec).project_onto(&cam, &mut cache);
        ChamberTorches::new(session, spec).project_onto(&cam, &mut cache);
        ChamberGuardians::new(session).project_onto(&cam, &mut cache);
        if let Some(spark) = RelicSpark::from_session(session) {
            spark.project_onto(&cam, &mut cache);
        }

        // 3. Visible temple chamber block geometry (nearest cells first so the triangle budget is
        //    always spent on what is right in front of the adventurer!).
        TempleGeometry::from_session(session, spec).project_onto(&cam, &mut cache);
        cache
    }

    /// Number of visible projected triangles in the current frame.
    #[inline]
    #[must_use]
    pub const fn tri_count(&self) -> usize {
        self.tri_count as usize
    }

    /// Clears the cache for a new frame.
    pub fn reset(&mut self, palette: ChamberPalette) {
        self.tri_count = 0;
        self.sky_top = palette.sky_top;
        self.fog = palette.fog;
    }

    #[inline]
    pub(crate) fn push_tri(&mut self, tri: ScreenTri) {
        let idx = self.tri_count as usize;
        if idx < MAX_SCENE_TRIS {
            self.tris[idx] = tri;
            self.tri_count += 1;
        }
    }

    #[inline]
    pub(crate) fn tris(&self) -> &[ScreenTri] {
        &self.tris[..self.tri_count as usize]
    }

    #[inline]
    pub(crate) const fn sky_top(&self) -> (u8, u8, u8) {
        self.sky_top
    }

    #[inline]
    pub(crate) const fn fog(&self) -> (u8, u8, u8) {
        self.fog
    }
}

/// Axis-aligned or yaw-rotated 3D box with flat-shaded faces (skips bottom face to save tris).
#[derive(Clone, Copy)]
pub(crate) struct ShadedBox {
    center: Vec3,
    half: Vec3,
    yaw: u8,
    rgb: (u8, u8, u8),
}

impl ShadedBox {
    #[inline]
    pub(crate) const fn new(center: Vec3, half: Vec3, yaw: u8, rgb: (u8, u8, u8)) -> Self {
        Self {
            center,
            half,
            yaw,
            rgb,
        }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let half = self.half;
        let corners = [
            Vec3::new(-half.x, -half.y, -half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 0: L B Back
            Vec3::new(half.x, -half.y, -half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 1: R B Back
            Vec3::new(half.x, -half.y, half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 2: R B Front
            Vec3::new(-half.x, -half.y, half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 3: L B Front
            Vec3::new(-half.x, half.y, -half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 4: L T Back
            Vec3::new(half.x, half.y, -half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 5: R T Back
            Vec3::new(half.x, half.y, half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 6: R T Front
            Vec3::new(-half.x, half.y, half.z)
                .rotate_y(self.yaw)
                .add(self.center), // 7: L T Front
        ];

        // Top (+Y)
        cam.project_quad(
            cache,
            [corners[4], corners[5], corners[6], corners[7]],
            FaceMaterial::one_sided(self.rgb, 275),
        );
        // Back (-Z, faces trailing camera when yaw=0)
        cam.project_quad(
            cache,
            [corners[0], corners[1], corners[5], corners[4]],
            FaceMaterial::one_sided(self.rgb, 235),
        );
        // Front (+Z)
        cam.project_quad(
            cache,
            [corners[2], corners[3], corners[7], corners[6]],
            FaceMaterial::one_sided(self.rgb, 215),
        );
        // Right (+X)
        cam.project_quad(
            cache,
            [corners[1], corners[2], corners[6], corners[5]],
            FaceMaterial::one_sided(self.rgb, 195),
        );
        // Left (-X)
        cam.project_quad(
            cache,
            [corners[3], corners[0], corners[4], corners[7]],
            FaceMaterial::one_sided(self.rgb, 175),
        );
    }
}
