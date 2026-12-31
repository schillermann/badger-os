//! Zero-heap, zero-float flat-shaded 3D polygon pipeline and scanline Z-buffer rasterizer
//! implementing [`MediaSurfaceSource`] and [`GameHud`] (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_abi::LanguageTag;
use badger_compositor::{Color, GameHud, HudOverlay, HudText, MediaSurfaceSource};

use crate::chamber::{
    ChamberPalette, ChamberSpec, CELL_PIT, CELL_WALL, GRID_D, GRID_W, MAX_GUARDIANS, MAX_LEVERS,
    MAX_RELICS, MAX_TORCHES, STEP_Y_Q8,
};
use crate::engine::{GamePhase, TombBadgerSession};
use crate::math::{
    cos_q8, shade_and_fog_rgb565, sin_q8, unpack_rgb565, Vec3, Q8_ONE, SURFACE_HEIGHT,
    SURFACE_WIDTH,
};

/// Stable [`MediaSurfaceSource`] surface identifier for Tomb Badger (`"TOMB"`).
pub const TOMB_BADGER_SURFACE_ID: u32 = 0x544F_4D42;

/// Maximum pre-projected screen-space triangles cached per frame (`176 × 18 B = 3,168 B`).
pub const MAX_SCENE_TRIS: usize = 176;

/// Near clipping plane depth in camera Q8 units (`0.35` blocks).
const NEAR_Z_Q8: i32 = 90;
/// Far visibility culling distance in camera Q8 units (`7.5` blocks).
const FAR_Z_Q8: i32 = 1_920;
/// Horizontal & vertical perspective focal scale for `320×180`.
const FOV_SCALE: i32 = 195;
const HALF_W: i32 = (SURFACE_WIDTH / 2) as i32;
const HALF_H: i32 = (SURFACE_HEIGHT / 2) as i32;

/// Camera downward pitch (`~14°`) in Q8 (`sin ≈ 62`, `cos ≈ 248`).
const CAM_PITCH_SIN_Q8: i32 = 62;
const CAM_PITCH_COS_Q8: i32 = 248;

const ACCENT_GOLD: Color = Color::rgb(0xFF, 0xCC, 0x38);
const ACCENT_TEAL: Color = Color::rgb(0x38, 0xD8, 0xC8);
const ACCENT_RED: Color = Color::rgb(0xFF, 0x48, 0x48);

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
    pub const fn empty() -> Self {
        Self {
            tris: [ScreenTri::EMPTY; MAX_SCENE_TRIS],
            tri_count: 0,
            sky_top: (0x10, 0x14, 0x24),
            fog: (0x1E, 0x1B, 0x26),
        }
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
    fn push_tri(&mut self, tri: ScreenTri) {
        let idx = self.tri_count as usize;
        if idx < MAX_SCENE_TRIS {
            self.tris[idx] = tri;
            self.tri_count += 1;
        }
    }
}

/// Camera transform parameters for projecting world vertices into camera space.
#[derive(Clone, Copy)]
struct Camera {
    pos: Vec3,
    sin_yaw: i32,
    cos_yaw: i32,
    fog: (u8, u8, u8),
    flicker_q8: i32,
}

impl Camera {
    fn from_session(session: &TombBadgerSession) -> Self {
        let spec = session.chamber().spec();
        let yaw = session.player_yaw();
        let sin_y = sin_q8(yaw);
        let cos_y = cos_q8(yaw);

        // Trailing 3rd-person camera behind and above the Badger adventurer.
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

    #[inline]
    fn world_to_cam(&self, w: Vec3) -> Vec3 {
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
    fn project(&self, c: Vec3) -> (i32, i32, u16) {
        let z = c.z.max(NEAR_Z_Q8);
        let sx = HALF_W + (c.x * FOV_SCALE) / z;
        let sy = HALF_H - (c.y * FOV_SCALE) / z;
        (sx, sy, z.min(65_535) as u16)
    }

    /// Clips `world` triangle against near plane, backfaces, and emits 0..=2 sorted `ScreenTri`s.
    #[allow(clippy::too_many_arguments)]
    fn emit_world_tri(
        &self,
        cache: &mut SceneCache,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        base_rgb: (u8, u8, u8),
        shade_q8: i32,
        two_sided: bool,
    ) {
        if cache.tri_count as usize >= MAX_SCENE_TRIS {
            return;
        }
        let c0 = self.world_to_cam(w0);
        let c1 = self.world_to_cam(w1);
        let c2 = self.world_to_cam(w2);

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
        let color565 = shade_and_fog_rgb565(base_rgb, shade_q8 + self.flicker_q8, self.fog, fog_q8);

        match inside_count {
            3 => self.push_cam_tri(cache, c0, c1, c2, color565, two_sided),
            1 => {
                let (a, b, c) = if in0 {
                    (c0, c1, c2)
                } else if in1 {
                    (c1, c2, c0)
                } else {
                    (c2, c0, c1)
                };
                let ab = clip_edge_near(a, b);
                let ac = clip_edge_near(a, c);
                self.push_cam_tri(cache, a, ab, ac, color565, two_sided);
            }
            2 => {
                let (a, b, c) = if !in0 {
                    (c1, c2, c0)
                } else if !in1 {
                    (c2, c0, c1)
                } else {
                    (c0, c1, c2)
                };
                let ac = clip_edge_near(a, c);
                let bc = clip_edge_near(b, c);
                self.push_cam_tri(cache, a, b, bc, color565, two_sided);
                self.push_cam_tri(cache, a, bc, ac, color565, two_sided);
            }
            _ => {}
        }
    }

    /// Emits a convex quad `(w0, w1, w2, w3)` in CCW order as two flat-shaded triangles.
    #[allow(clippy::too_many_arguments)]
    fn emit_world_quad(
        &self,
        cache: &mut SceneCache,
        w0: Vec3,
        w1: Vec3,
        w2: Vec3,
        w3: Vec3,
        base_rgb: (u8, u8, u8),
        shade_q8: i32,
        two_sided: bool,
    ) {
        self.emit_world_tri(cache, w0, w1, w2, base_rgb, shade_q8, two_sided);
        self.emit_world_tri(cache, w0, w2, w3, base_rgb, shade_q8, two_sided);
    }

    fn push_cam_tri(
        &self,
        cache: &mut SceneCache,
        c0: Vec3,
        c1: Vec3,
        c2: Vec3,
        color565: u16,
        two_sided: bool,
    ) {
        let (mut x0, mut y0, mut z0) = self.project(c0);
        let (mut x1, mut y1, mut z1) = self.project(c1);
        let (mut x2, mut y2, mut z2) = self.project(c2);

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

        cache.push_tri(ScreenTri {
            x0: x0.clamp(-2048, 2048) as i16,
            x1: x1.clamp(-2048, 2048) as i16,
            x2: x2.clamp(-2048, 2048) as i16,
            z0,
            z1,
            z2,
            color565,
            y0: cy0,
            y1: cy1,
            y2: cy2,
            _pad: 0,
        });
    }
}

#[inline]
fn clip_edge_near(inside: Vec3, outside: Vec3) -> Vec3 {
    let denom = inside.z - outside.z;
    if denom == 0 {
        return Vec3::new(inside.x, inside.y, NEAR_Z_Q8);
    }
    let num = inside.z - NEAR_Z_Q8;
    let x = inside.x + ((outside.x - inside.x) * num) / denom;
    let y = inside.y + ((outside.y - inside.y) * num) / denom;
    Vec3::new(x, y, NEAR_Z_Q8)
}

/// Rebuilds the pre-projected flat-shaded 3D scene cache for `session`.
pub fn rebuild_scene(session: &TombBadgerSession, cache: &mut SceneCache) {
    let spec = session.chamber().spec();
    cache.reset(spec.palette);
    let cam = Camera::from_session(session);

    // 1. Articulated low-poly 3D Badger adventurer + ground shadow (highest priority).
    emit_badger_adventurer(&cam, cache, session);

    // 2. Interactive props: Exit Gate, Levers, Golden Relics, Torches, Guardians, Relic Spark.
    emit_exit_gate(&cam, cache, session, spec);
    emit_levers(&cam, cache, session, spec);
    emit_relics(&cam, cache, session, spec);
    emit_torches(&cam, cache, session, spec);
    emit_guardians(&cam, cache, session);
    emit_spark(&cam, cache, session);

    // 3. Visible temple chamber block geometry (nearest cells first so the triangle budget is
    //    always spent on what is right in front of the adventurer!).
    emit_temple_geometry(&cam, cache, session, spec);
}

/// Emits an axis-aligned or yaw-rotated 3D box with shaded faces (skips bottom face to save tris).
fn emit_box(
    cam: &Camera,
    cache: &mut SceneCache,
    center: Vec3,
    half: Vec3,
    yaw: u8,
    rgb: (u8, u8, u8),
) {
    let corners = [
        Vec3::new(-half.x, -half.y, -half.z)
            .rotate_y(yaw)
            .add(center), // 0: L B Back
        Vec3::new(half.x, -half.y, -half.z)
            .rotate_y(yaw)
            .add(center), // 1: R B Back
        Vec3::new(half.x, -half.y, half.z).rotate_y(yaw).add(center), // 2: R B Front
        Vec3::new(-half.x, -half.y, half.z)
            .rotate_y(yaw)
            .add(center), // 3: L B Front
        Vec3::new(-half.x, half.y, -half.z)
            .rotate_y(yaw)
            .add(center), // 4: L T Back
        Vec3::new(half.x, half.y, -half.z).rotate_y(yaw).add(center), // 5: R T Back
        Vec3::new(half.x, half.y, half.z).rotate_y(yaw).add(center),  // 6: R T Front
        Vec3::new(-half.x, half.y, half.z).rotate_y(yaw).add(center), // 7: L T Front
    ];

    // Top (+Y)
    cam.emit_world_quad(
        cache, corners[4], corners[5], corners[6], corners[7], rgb, 275, false,
    );
    // Back (-Z, faces trailing camera when yaw=0)
    cam.emit_world_quad(
        cache, corners[0], corners[1], corners[5], corners[4], rgb, 235, false,
    );
    // Front (+Z)
    cam.emit_world_quad(
        cache, corners[2], corners[3], corners[7], corners[6], rgb, 215, false,
    );
    // Right (+X)
    cam.emit_world_quad(
        cache, corners[1], corners[2], corners[6], corners[5], rgb, 195, false,
    );
    // Left (-X)
    cam.emit_world_quad(
        cache, corners[3], corners[0], corners[4], corners[7], rgb, 175, false,
    );
}

/// Emits the classic PS1-style low-poly 3D Badger adventurer + ground drop-shadow.
fn emit_badger_adventurer(cam: &Camera, cache: &mut SceneCache, session: &TombBadgerSession) {
    // Blink briefly while invulnerable after taking damage.
    if session.invuln_timer() > 0 && (session.tick() & 2) != 0 {
        return;
    }

    let px = session.player_x_q8();
    let py = session.player_y_q8();
    let pz = session.player_z_q8();
    let yaw = session.player_yaw();

    // 1. Ground blob-shadow directly under the Badger for crystal-clear 3D jump depth!
    let spec = session.chamber().spec();
    if let Some(floor_y) = spec.floor_y_q8(px >> 8, pz >> 8) {
        let sy = floor_y + 3;
        let r = 46;
        let s0 = Vec3::new(px - r, sy, pz - r);
        let s1 = Vec3::new(px + r, sy, pz - r);
        let s2 = Vec3::new(px + r, sy, pz + r);
        let s3 = Vec3::new(px - r, sy, pz + r);
        cam.emit_world_quad(cache, s0, s1, s2, s3, (0x12, 0x10, 0x16), 256, true);
    }

    let swing = if session.is_moving() && session.is_grounded() {
        sin_q8(session.run_phase().wrapping_mul(16)) >> 3 // -32..=32
    } else if !session.is_grounded() {
        22
    } else {
        0
    };

    // 2. Boots / legs (animated swing).
    let leg_l = Vec3::new(-16, 26, swing)
        .rotate_y(yaw)
        .add(Vec3::new(px, py, pz));
    let leg_r = Vec3::new(16, 26, -swing)
        .rotate_y(yaw)
        .add(Vec3::new(px, py, pz));
    emit_box(
        cam,
        cache,
        leg_l,
        Vec3::new(11, 26, 12),
        yaw,
        (0x3A, 0x30, 0x2C),
    );
    emit_box(
        cam,
        cache,
        leg_r,
        Vec3::new(11, 26, 12),
        yaw,
        (0x3A, 0x30, 0x2C),
    );

    // 3. Explorer teal/khaki vest torso (classic TR1 silhouette!).
    let torso = Vec3::new(px, py + 76, pz);
    emit_box(
        cam,
        cache,
        torso,
        Vec3::new(28, 28, 17),
        yaw,
        (0x2A, 0x8A, 0x86),
    );

    // 4. Leather explorer backpack on the Badger's back (-Z in local space).
    let pack = Vec3::new(0, 78, -22)
        .rotate_y(yaw)
        .add(Vec3::new(px, py, pz));
    emit_box(
        cam,
        cache,
        pack,
        Vec3::new(20, 22, 10),
        yaw,
        (0x7E, 0x4E, 0x28),
    );

    // 5. Striped Badger head + white snout blaze.
    let head = Vec3::new(px, py + 124, pz);
    emit_box(
        cam,
        cache,
        head,
        Vec3::new(20, 19, 20),
        yaw,
        (0x26, 0x2A, 0x34),
    );
    let stripe = Vec3::new(0, 128, 2)
        .rotate_y(yaw)
        .add(Vec3::new(px, py, pz));
    emit_box(
        cam,
        cache,
        stripe,
        Vec3::new(7, 18, 21),
        yaw,
        (0xF2, 0xF4, 0xF8),
    );
}

/// Emits the heavy stone exit gate (slides upward when opened) and glowing golden exit portal.
fn emit_exit_gate(
    cam: &Camera,
    cache: &mut SceneCache,
    session: &TombBadgerSession,
    spec: &ChamberSpec,
) {
    let (gx, gz) = spec.gate;
    let floor_y = spec.floor_y_q8(gx as i32, gz as i32).unwrap_or(STEP_Y_Q8);
    let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
    let open_lift = (session.gate_open_progress() as i32) * 3;

    // Glowing golden temple portal behind the gate.
    let p_y0 = floor_y;
    let p_y1 = floor_y + 240;
    let pz = cz + 60;
    let pulse = 230 + (sin_q8((session.tick().wrapping_mul(7)) as u8) >> 3);
    cam.emit_world_quad(
        cache,
        Vec3::new(cx - 88, p_y0, pz),
        Vec3::new(cx + 88, p_y0, pz),
        Vec3::new(cx + 88, p_y1, pz),
        Vec3::new(cx - 88, p_y1, pz),
        if session.is_gate_open() {
            (0xFF, 0xD2, 0x42)
        } else {
            (0x48, 0x32, 0x4E)
        },
        pulse,
        true,
    );

    // Heavy stone gate slab (slides upward out of the way when unlocked!).
    if open_lift < 240 {
        let slab_cy = floor_y + 120 + open_lift;
        emit_box(
            cam,
            cache,
            Vec3::new(cx, slab_cy, cz - 30),
            Vec3::new(108, 120, 26),
            0,
            (0x6E, 0x62, 0x58),
        );
    }
}

/// Emits ancient stone levers/switches (amber when unpulled, bright emerald when activated).
fn emit_levers(
    cam: &Camera,
    cache: &mut SceneCache,
    session: &TombBadgerSession,
    spec: &ChamberSpec,
) {
    let count = (spec.lever_count as usize).min(MAX_LEVERS);
    for idx in 0..count {
        let (gx, gz) = spec.levers[idx];
        let floor_y = spec.floor_y_q8(gx as i32, gz as i32).unwrap_or(STEP_Y_Q8);
        let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
        let pulled = session.is_lever_pulled(idx);
        let rgb = if pulled {
            (0x38, 0xE2, 0x7A)
        } else {
            (0xE8, 0x58, 0x2E)
        };
        // Pedestal + switch handle.
        emit_box(
            cam,
            cache,
            Vec3::new(cx, floor_y + 42, cz),
            Vec3::new(36, 42, 36),
            0,
            spec.palette.trim,
        );
        let handle_y = if pulled { floor_y + 92 } else { floor_y + 114 };
        emit_box(
            cam,
            cache,
            Vec3::new(cx, handle_y, cz),
            Vec3::new(14, 24, 14),
            if pulled { 32 } else { 0 },
            rgb,
        );
    }
}

/// Emits spinning 3D Golden Relics (double-pyramid octahedrons).
fn emit_relics(
    cam: &Camera,
    cache: &mut SceneCache,
    session: &TombBadgerSession,
    spec: &ChamberSpec,
) {
    let count = (spec.relic_count as usize).min(MAX_RELICS);
    let spin = (session.tick().wrapping_mul(5)) as u8;
    let bob = sin_q8((session.tick().wrapping_mul(6)) as u8) >> 4;

    for idx in 0..count {
        if session.is_relic_collected(idx) {
            continue;
        }
        let (gx, gz) = spec.relics[idx];
        let floor_y = spec.floor_y_q8(gx as i32, gz as i32).unwrap_or(STEP_Y_Q8);
        let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
        let cy = floor_y + 92 + bob;

        let top = Vec3::new(cx, cy + 44, cz);
        let bot = Vec3::new(cx, cy - 44, cz);
        let r = 30;
        let ring = [
            Vec3::new(r, 0, 0).rotate_y(spin).add(Vec3::new(cx, cy, cz)),
            Vec3::new(0, 0, r).rotate_y(spin).add(Vec3::new(cx, cy, cz)),
            Vec3::new(-r, 0, 0)
                .rotate_y(spin)
                .add(Vec3::new(cx, cy, cz)),
            Vec3::new(0, 0, -r)
                .rotate_y(spin)
                .add(Vec3::new(cx, cy, cz)),
        ];
        for i in 0..4 {
            let next = (i + 1) & 3;
            let shade_top = 240 + ((i as i32) * 20);
            let shade_bot = 170 + ((i as i32) * 15);
            cam.emit_world_tri(
                cache,
                ring[i],
                ring[next],
                top,
                (0xFF, 0xD2, 0x36),
                shade_top,
                true,
            );
            cam.emit_world_tri(
                cache,
                ring[next],
                ring[i],
                bot,
                (0xE8, 0xA4, 0x20),
                shade_bot,
                true,
            );
        }
    }
}

/// Emits flickering temple braziers/torches.
fn emit_torches(
    cam: &Camera,
    cache: &mut SceneCache,
    session: &TombBadgerSession,
    spec: &ChamberSpec,
) {
    let count = (spec.torch_count as usize).min(MAX_TORCHES);
    let flicker = sin_q8((session.tick().wrapping_mul(17)) as u8) >> 4;

    for idx in 0..count {
        let (gx, gz) = spec.torches[idx];
        let floor_y = spec.floor_y_q8(gx as i32, gz as i32).unwrap_or(STEP_Y_Q8);
        let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
        // Stone brazier stand + flickering orange-gold flame pyramid.
        let base_y = floor_y + 92;
        let tip = Vec3::new(cx, base_y + 58 + flicker, cz);
        let r = 24;
        let b0 = Vec3::new(cx - r, base_y, cz - r);
        let b1 = Vec3::new(cx + r, base_y, cz - r);
        let b2 = Vec3::new(cx + r, base_y, cz + r);
        let b3 = Vec3::new(cx - r, base_y, cz + r);
        cam.emit_world_tri(cache, b0, b1, tip, (0xFF, 0x9E, 0x24), 300, true);
        cam.emit_world_tri(cache, b1, b2, tip, (0xFF, 0x6E, 0x1A), 280, true);
        cam.emit_world_tri(cache, b2, b3, tip, (0xFF, 0xB8, 0x38), 310, true);
        cam.emit_world_tri(cache, b3, b0, tip, (0xFF, 0x82, 0x20), 290, true);
    }
}

/// Emits patrolling low-poly 3D Stone Scarab guardians.
fn emit_guardians(cam: &Camera, cache: &mut SceneCache, session: &TombBadgerSession) {
    for idx in 0..MAX_GUARDIANS {
        let Some((gx, gy, gz, yaw)) = session.guardian_pose(idx) else {
            continue;
        };
        // Crimson-obsidian armored beetle shell + glowing amber core.
        emit_box(
            cam,
            cache,
            Vec3::new(gx, gy + 36, gz),
            Vec3::new(42, 26, 48),
            yaw,
            (0x9E, 0x26, 0x36),
        );
        emit_box(
            cam,
            cache,
            Vec3::new(gx, gy + 66, gz),
            Vec3::new(18, 12, 22),
            yaw,
            (0xFF, 0xB4, 0x28),
        );
    }
}

/// Emits the player's active Relic Spark projectile bolt if airborne.
fn emit_spark(cam: &Camera, cache: &mut SceneCache, session: &TombBadgerSession) {
    let Some((sx, sy, sz)) = session.spark_pos() else {
        return;
    };
    let r = 18;
    let c = Vec3::new(sx, sy, sz);
    let top = Vec3::new(sx, sy + r, sz);
    let bot = Vec3::new(sx, sy - r, sz);
    let l = Vec3::new(sx - r, sy, sz);
    let ri = Vec3::new(sx + r, sy, sz);
    cam.emit_world_tri(cache, l, ri, top, (0x54, 0xF4, 0xFF), 320, true);
    cam.emit_world_tri(cache, ri, l, bot, (0xFF, 0xF2, 0x7A), 320, true);
    let _ = c;
}

/// Emits visible flat-shaded temple floor tiles, climbable ledge risers, and stone walls, ordered
/// nearest-first from the player so nearby platforms always render within `MAX_SCENE_TRIS`.
fn emit_temple_geometry(
    cam: &Camera,
    cache: &mut SceneCache,
    session: &TombBadgerSession,
    spec: &ChamberSpec,
) {
    let pgx = (session.player_x_q8() >> 8).clamp(0, (GRID_W - 1) as i32);
    let pgz = (session.player_z_q8() >> 8).clamp(0, (GRID_D - 1) as i32);
    let pal = spec.palette;

    // Emit concentric Manhattan rings `dist = 0..=6` around the player.
    for ring in 0..=6i32 {
        if cache.tri_count as usize >= MAX_SCENE_TRIS - 2 {
            break;
        }
        for dz in -ring..=ring {
            let rem = ring - dz.abs();
            let dx_opts = if rem == 0 { [0, 99] } else { [-rem, rem] };
            for dx in dx_opts {
                if dx == 99 {
                    continue;
                }
                let gx = pgx + dx;
                let gz = pgz + dz;
                if gx < 0 || gz < 0 || gx >= GRID_W as i32 || gz >= GRID_D as i32 {
                    continue;
                }
                emit_cell_geometry(cam, cache, spec, gx, gz, pal);
            }
        }
    }
}

fn emit_cell_geometry(
    cam: &Camera,
    cache: &mut SceneCache,
    spec: &ChamberSpec,
    gx: i32,
    gz: i32,
    pal: ChamberPalette,
) {
    let cell = spec.cell(gx, gz);
    let x0 = gx * Q8_ONE;
    let x1 = x0 + Q8_ONE;
    let z0 = gz * Q8_ONE;
    let z1 = z0 + Q8_ONE;

    // Quick frustum-behind check for cell center.
    let center_cam = cam.world_to_cam(Vec3::new(x0 + 128, STEP_Y_Q8 * 2, z0 + 128));
    if center_cam.z < -260 || center_cam.z > FAR_Z_Q8 {
        return;
    }

    if cell == CELL_WALL {
        // Emit only faces of a solid wall that border a non-wall walkable/pit cell!
        let y_bot = 0;
        let y_top = STEP_Y_Q8 * 5;
        // South face (-Z)
        if spec.cell(gx, gz - 1) < CELL_WALL {
            cam.emit_world_quad(
                cache,
                Vec3::new(x0, y_bot, z0),
                Vec3::new(x1, y_bot, z0),
                Vec3::new(x1, y_top, z0),
                Vec3::new(x0, y_top, z0),
                pal.wall,
                225,
                false,
            );
        }
        // North face (+Z)
        if spec.cell(gx, gz + 1) < CELL_WALL {
            cam.emit_world_quad(
                cache,
                Vec3::new(x1, y_bot, z1),
                Vec3::new(x0, y_bot, z1),
                Vec3::new(x0, y_top, z1),
                Vec3::new(x1, y_top, z1),
                pal.wall,
                210,
                false,
            );
        }
        // West face (-X)
        if spec.cell(gx - 1, gz) < CELL_WALL {
            cam.emit_world_quad(
                cache,
                Vec3::new(x0, y_bot, z1),
                Vec3::new(x0, y_bot, z0),
                Vec3::new(x0, y_top, z0),
                Vec3::new(x0, y_top, z1),
                pal.wall,
                185,
                false,
            );
        }
        // East face (+X)
        if spec.cell(gx + 1, gz) < CELL_WALL {
            cam.emit_world_quad(
                cache,
                Vec3::new(x1, y_bot, z0),
                Vec3::new(x1, y_bot, z1),
                Vec3::new(x1, y_top, z1),
                Vec3::new(x1, y_top, z0),
                pal.wall,
                195,
                false,
            );
        }
        return;
    }

    if cell == CELL_PIT {
        // Deep pit glow floor at y = -96.
        let y = -96;
        cam.emit_world_quad(
            cache,
            Vec3::new(x0, y, z0),
            Vec3::new(x1, y, z0),
            Vec3::new(x1, y, z1),
            Vec3::new(x0, y, z1),
            pal.pit,
            245,
            false,
        );
        return;
    }

    // Walkable stone floor block with subtle alternating checkerboard for crisp 3D depth cues!
    let top_y = (cell as i32) * STEP_Y_Q8;
    let floor_rgb = if ((gx + gz) & 1) == 0 {
        pal.floor_a
    } else {
        pal.floor_b
    };
    let top_shade = 235 + (cell as i32) * 8;
    cam.emit_world_quad(
        cache,
        Vec3::new(x0, top_y, z0),
        Vec3::new(x1, top_y, z0),
        Vec3::new(x1, top_y, z1),
        Vec3::new(x0, top_y, z1),
        floor_rgb,
        top_shade,
        false,
    );

    // Emit exposed vertical step/ledge risers wherever an adjacent cell is lower!
    let neigh_y = |nx: i32, nz: i32| -> i32 {
        let nc = spec.cell(nx, nz);
        if nc == CELL_PIT {
            -96
        } else if nc >= CELL_WALL {
            top_y
        } else {
            (nc as i32) * STEP_Y_Q8
        }
    };

    // South riser (-Z)
    let sy = neigh_y(gx, gz - 1);
    if sy < top_y {
        cam.emit_world_quad(
            cache,
            Vec3::new(x0, sy, z0),
            Vec3::new(x1, sy, z0),
            Vec3::new(x1, top_y, z0),
            Vec3::new(x0, top_y, z0),
            pal.trim,
            210,
            false,
        );
    }
    // North riser (+Z)
    let ny = neigh_y(gx, gz + 1);
    if ny < top_y {
        cam.emit_world_quad(
            cache,
            Vec3::new(x1, ny, z1),
            Vec3::new(x0, ny, z1),
            Vec3::new(x0, top_y, z1),
            Vec3::new(x1, top_y, z1),
            pal.trim,
            195,
            false,
        );
    }
    // West riser (-X)
    let wy = neigh_y(gx - 1, gz);
    if wy < top_y {
        cam.emit_world_quad(
            cache,
            Vec3::new(x0, wy, z1),
            Vec3::new(x0, wy, z0),
            Vec3::new(x0, top_y, z0),
            Vec3::new(x0, top_y, z1),
            pal.trim,
            175,
            false,
        );
    }
    // East riser (+X)
    let ey = neigh_y(gx + 1, gz);
    if ey < top_y {
        cam.emit_world_quad(
            cache,
            Vec3::new(x1, ey, z0),
            Vec3::new(x1, ey, z1),
            Vec3::new(x1, top_y, z1),
            Vec3::new(x1, top_y, z0),
            pal.trim,
            185,
            false,
        );
    }
}

/// Interpolates `(x, z)` along edge `(x_a, y_a, z_a) -> (x_b, y_b, z_b)` at scanline `y`.
#[inline]
fn interp_edge(x_a: i32, y_a: i32, z_a: i32, x_b: i32, y_b: i32, z_b: i32, y: i32) -> (i32, i32) {
    let dy = y_b - y_a;
    if dy <= 0 {
        return (x_a, z_a);
    }
    let t = y - y_a;
    let x = x_a + ((x_b - x_a) * t) / dy;
    let z = z_a + ((z_b - z_a) * t) / dy;
    (x, z)
}

impl MediaSurfaceSource for TombBadgerSession {
    fn sample(&self, surface_id: u32, x: u32, y: u32) -> Color {
        let mut px = [Color::rgb(0, 0, 0)];
        self.sample_row(surface_id, x, y, &mut px);
        px[0]
    }

    fn sample_row(&self, surface_id: u32, x_start: u32, y: u32, out: &mut [Color]) {
        if surface_id != TOMB_BADGER_SURFACE_ID || y >= SURFACE_HEIGHT {
            for slot in out.iter_mut() {
                *slot = Color::rgb(0x0A, 0x0C, 0x14);
            }
            return;
        }

        let scene = self.scene_cache();
        let py = y as i32;

        // 1. Fill cavernous temple vault gradient background + initialize 640-byte stack Z-buffer!
        let bg_rgb = {
            let t = (py * 256) / (SURFACE_HEIGHT as i32);
            let inv = 256 - t;
            Color::rgb(
                ((scene.sky_top.0 as i32 * inv + scene.fog.0 as i32 * t) >> 8) as u8,
                ((scene.sky_top.1 as i32 * inv + scene.fog.1 as i32 * t) >> 8) as u8,
                ((scene.sky_top.2 as i32 * inv + scene.fog.2 as i32 * t) >> 8) as u8,
            )
        };
        for slot in out.iter_mut() {
            *slot = bg_rgb;
        }

        let x_begin = x_start as i32;
        let x_end = x_begin + out.len() as i32;
        let mut zbuf = [u16::MAX; SURFACE_WIDTH as usize];

        // 2. Scanline Z-buffered flat-shaded polygon rasterization (zero heap, zero float!).
        let count = scene.tri_count();
        for tri in &scene.tris[..count] {
            let y0 = tri.y0 as i32;
            let y2 = tri.y2 as i32;
            if py < y0 || py > y2 {
                continue;
            }
            let y1 = tri.y1 as i32;

            // Long edge (0 -> 2) and active short edge (0 -> 1 or 1 -> 2).
            let (mut xl, mut zl) = interp_edge(
                tri.x0 as i32,
                y0,
                tri.z0 as i32,
                tri.x2 as i32,
                y2,
                tri.z2 as i32,
                py,
            );
            let (mut xr, mut zr) = if py < y1 || y1 == y2 {
                interp_edge(
                    tri.x0 as i32,
                    y0,
                    tri.z0 as i32,
                    tri.x1 as i32,
                    y1,
                    tri.z1 as i32,
                    py,
                )
            } else {
                interp_edge(
                    tri.x1 as i32,
                    y1,
                    tri.z1 as i32,
                    tri.x2 as i32,
                    y2,
                    tri.z2 as i32,
                    py,
                )
            };

            if xl > xr {
                core::mem::swap(&mut xl, &mut xr);
                core::mem::swap(&mut zl, &mut zr);
            }

            let span_start = xl.max(x_begin).max(0);
            let span_end = (xr + 1).min(x_end).min(SURFACE_WIDTH as i32);
            if span_start >= span_end {
                continue;
            }

            let color = unpack_rgb565(tri.color565);
            let dx = (xr - xl).max(1);
            let dz_q8 = ((zr - zl) << 8) / dx;
            let mut z_q8 = (zl << 8) + dz_q8 * (span_start - xl);

            for sx in span_start..span_end {
                let z = (z_q8 >> 8).clamp(0, 65_535) as u16;
                let zi = sx as usize;
                if z < zbuf[zi] {
                    zbuf[zi] = z;
                    out[(sx - x_begin) as usize] = color;
                }
                z_q8 += dz_q8;
            }
        }
    }

    fn game_hud(&self, surface_id: u32) -> Option<GameHud> {
        if surface_id != TOMB_BADGER_SURFACE_ID {
            return None;
        }
        let hud = GameHud::empty().with_sidebar(self.hud_sidebar());
        let is_de = self.language() == LanguageTag::DE;
        Some(match self.phase() {
            GamePhase::Paused => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "PAUSE" } else { "PAUSED" }),
                accent: ACCENT_TEAL,
            }),
            GamePhase::ChamberClear => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de {
                    "KAMMER FREI!"
                } else {
                    "CHAMBER CLEAR!"
                }),
                accent: ACCENT_GOLD,
            }),
            GamePhase::GameOver => hud.with_overlay(HudOverlay::Banner {
                title: HudText::from_str_lossy(if is_de { "GEFALLEN!" } else { "FALLEN!" }),
                accent: ACCENT_RED,
            }),
            GamePhase::Playing => hud,
        })
    }
}
