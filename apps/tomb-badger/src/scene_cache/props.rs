//! Immutable low-poly 3D actor and interactive temple prop value objects that project themselves
//! into [`SceneCache`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use crate::camera::{Camera, FaceMaterial};
use crate::chamber::{ChamberSpec, MAX_GUARDIANS, MAX_LEVERS, MAX_RELICS, MAX_TORCHES, STEP_Y_Q8};
use crate::engine::TombBadgerSession;
use crate::math::{sin_q8, Vec3};

use super::{SceneCache, ShadedBox};

/// Articulated PS1-style low-poly 3D Badger adventurer and ground drop-shadow.
#[derive(Clone, Copy)]
pub(crate) struct BadgerAdventurer {
    pos: Vec3,
    yaw: u8,
    floor_y: Option<i32>,
    leg_swing: i32,
}

impl BadgerAdventurer {
    /// Captures the adventurer's pose for the current frame, or `None` while invulnerability-blinking.
    pub(crate) fn from_session(session: &TombBadgerSession) -> Option<Self> {
        if session.invuln_timer() > 0 && (session.tick() & 2) != 0 {
            return None;
        }
        let px = session.player_x_q8();
        let py = session.player_y_q8();
        let pz = session.player_z_q8();
        let floor_y = session.chamber().spec().floor_y_q8(px >> 8, pz >> 8);
        let leg_swing = if session.is_moving() && session.is_grounded() {
            sin_q8(session.run_phase().wrapping_mul(16)) >> 3 // -32..=32
        } else if !session.is_grounded() {
            22
        } else {
            0
        };
        Some(Self {
            pos: Vec3::new(px, py, pz),
            yaw: session.player_yaw(),
            floor_y,
            leg_swing,
        })
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let Vec3 {
            x: px,
            y: py,
            z: pz,
        } = self.pos;

        // 1. Ground blob-shadow directly under the Badger for crystal-clear 3D jump depth!
        if let Some(floor_y) = self.floor_y {
            let sy = floor_y + 3;
            let r = 46;
            cam.project_quad(
                cache,
                [
                    Vec3::new(px - r, sy, pz - r),
                    Vec3::new(px + r, sy, pz - r),
                    Vec3::new(px + r, sy, pz + r),
                    Vec3::new(px - r, sy, pz + r),
                ],
                FaceMaterial::two_sided((0x12, 0x10, 0x16), 256),
            );
        }

        // 2. Boots / legs (animated swing).
        let leg_l = Vec3::new(-16, 26, self.leg_swing)
            .rotate_y(self.yaw)
            .add(self.pos);
        let leg_r = Vec3::new(16, 26, -self.leg_swing)
            .rotate_y(self.yaw)
            .add(self.pos);
        ShadedBox::new(leg_l, Vec3::new(11, 26, 12), self.yaw, (0x3A, 0x30, 0x2C))
            .project_onto(cam, cache);
        ShadedBox::new(leg_r, Vec3::new(11, 26, 12), self.yaw, (0x3A, 0x30, 0x2C))
            .project_onto(cam, cache);

        // 3. Explorer teal/khaki vest torso (classic TR1 silhouette!).
        ShadedBox::new(
            Vec3::new(px, py + 76, pz),
            Vec3::new(28, 28, 17),
            self.yaw,
            (0x2A, 0x8A, 0x86),
        )
        .project_onto(cam, cache);

        // 4. Leather explorer backpack on the Badger's back (-Z in local space).
        let pack = Vec3::new(0, 78, -22).rotate_y(self.yaw).add(self.pos);
        ShadedBox::new(pack, Vec3::new(20, 22, 10), self.yaw, (0x7E, 0x4E, 0x28))
            .project_onto(cam, cache);

        // 5. Striped Badger head + white snout blaze.
        ShadedBox::new(
            Vec3::new(px, py + 124, pz),
            Vec3::new(20, 19, 20),
            self.yaw,
            (0x26, 0x2A, 0x34),
        )
        .project_onto(cam, cache);
        let stripe = Vec3::new(0, 128, 2).rotate_y(self.yaw).add(self.pos);
        ShadedBox::new(stripe, Vec3::new(7, 18, 21), self.yaw, (0xF2, 0xF4, 0xF8))
            .project_onto(cam, cache);
    }
}

/// Heavy stone exit gate (slides upward when opened) and glowing golden exit portal.
#[derive(Clone, Copy)]
pub(crate) struct ExitGate {
    cx: i32,
    cz: i32,
    floor_y: i32,
    open_lift: i32,
    open: bool,
    pulse: i32,
}

impl ExitGate {
    pub(crate) fn from_session(session: &TombBadgerSession, spec: &ChamberSpec) -> Self {
        let (gx, gz) = spec.gate;
        let floor_y = spec.floor_y_q8(gx as i32, gz as i32).unwrap_or(STEP_Y_Q8);
        let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
        let open_lift = (session.gate_open_progress() as i32) * 3;
        let pulse = 230 + (sin_q8((session.tick().wrapping_mul(7)) as u8) >> 3);
        Self {
            cx,
            cz,
            floor_y,
            open_lift,
            open: session.is_gate_open(),
            pulse,
        }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        // Glowing golden temple portal behind the gate.
        let p_y0 = self.floor_y;
        let p_y1 = self.floor_y + 240;
        let pz = self.cz + 60;
        let portal_rgb = if self.open {
            (0xFF, 0xD2, 0x42)
        } else {
            (0x48, 0x32, 0x4E)
        };
        cam.project_quad(
            cache,
            [
                Vec3::new(self.cx - 88, p_y0, pz),
                Vec3::new(self.cx + 88, p_y0, pz),
                Vec3::new(self.cx + 88, p_y1, pz),
                Vec3::new(self.cx - 88, p_y1, pz),
            ],
            FaceMaterial::two_sided(portal_rgb, self.pulse),
        );

        // Heavy stone gate slab (slides upward out of the way when unlocked!).
        if self.open_lift < 240 {
            let slab_cy = self.floor_y + 120 + self.open_lift;
            ShadedBox::new(
                Vec3::new(self.cx, slab_cy, self.cz - 30),
                Vec3::new(108, 120, 26),
                0,
                (0x6E, 0x62, 0x58),
            )
            .project_onto(cam, cache);
        }
    }
}

/// Ancient stone lever pedestal and switch handle.
#[derive(Clone, Copy)]
struct LeverSwitch {
    cx: i32,
    cz: i32,
    floor_y: i32,
    pulled: bool,
    trim_rgb: (u8, u8, u8),
}

impl LeverSwitch {
    fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let rgb = if self.pulled {
            (0x38, 0xE2, 0x7A)
        } else {
            (0xE8, 0x58, 0x2E)
        };
        ShadedBox::new(
            Vec3::new(self.cx, self.floor_y + 42, self.cz),
            Vec3::new(36, 42, 36),
            0,
            self.trim_rgb,
        )
        .project_onto(cam, cache);
        let handle_y = if self.pulled {
            self.floor_y + 92
        } else {
            self.floor_y + 114
        };
        ShadedBox::new(
            Vec3::new(self.cx, handle_y, self.cz),
            Vec3::new(14, 24, 14),
            if self.pulled { 32 } else { 0 },
            rgb,
        )
        .project_onto(cam, cache);
    }
}

/// Collection of ancient stone levers in the active chamber.
#[derive(Clone, Copy)]
pub(crate) struct ChamberLevers<'a> {
    session: &'a TombBadgerSession,
    spec: &'a ChamberSpec,
}

impl<'a> ChamberLevers<'a> {
    pub(crate) const fn new(session: &'a TombBadgerSession, spec: &'a ChamberSpec) -> Self {
        Self { session, spec }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let count = (self.spec.lever_count as usize).min(MAX_LEVERS);
        for (idx, &(gx, gz)) in self.spec.levers.iter().enumerate().take(count) {
            let floor_y = self
                .spec
                .floor_y_q8(gx as i32, gz as i32)
                .unwrap_or(STEP_Y_Q8);
            let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
            LeverSwitch {
                cx,
                cz,
                floor_y,
                pulled: self.session.is_lever_pulled(idx),
                trim_rgb: self.spec.palette.trim,
            }
            .project_onto(cam, cache);
        }
    }
}

/// Spinning 3D Golden Relic (double-pyramid octahedron).
#[derive(Clone, Copy)]
struct GoldenRelic {
    center: Vec3,
    spin: u8,
}

impl GoldenRelic {
    fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let top = Vec3::new(self.center.x, self.center.y + 44, self.center.z);
        let bot = Vec3::new(self.center.x, self.center.y - 44, self.center.z);
        let r = 30;
        let ring = [
            Vec3::new(r, 0, 0).rotate_y(self.spin).add(self.center),
            Vec3::new(0, 0, r).rotate_y(self.spin).add(self.center),
            Vec3::new(-r, 0, 0).rotate_y(self.spin).add(self.center),
            Vec3::new(0, 0, -r).rotate_y(self.spin).add(self.center),
        ];
        for i in 0..4 {
            let next = (i + 1) & 3;
            let shade_top = 240 + ((i as i32) * 20);
            let shade_bot = 170 + ((i as i32) * 15);
            cam.project_tri(
                cache,
                [ring[i], ring[next], top],
                FaceMaterial::two_sided((0xFF, 0xD2, 0x36), shade_top),
            );
            cam.project_tri(
                cache,
                [ring[next], ring[i], bot],
                FaceMaterial::two_sided((0xE8, 0xA4, 0x20), shade_bot),
            );
        }
    }
}

/// Uncollected spinning Golden Relics in the active chamber.
#[derive(Clone, Copy)]
pub(crate) struct ChamberRelics<'a> {
    session: &'a TombBadgerSession,
    spec: &'a ChamberSpec,
}

impl<'a> ChamberRelics<'a> {
    pub(crate) const fn new(session: &'a TombBadgerSession, spec: &'a ChamberSpec) -> Self {
        Self { session, spec }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let count = (self.spec.relic_count as usize).min(MAX_RELICS);
        let spin = (self.session.tick().wrapping_mul(5)) as u8;
        let bob = sin_q8((self.session.tick().wrapping_mul(6)) as u8) >> 4;

        for (idx, &(gx, gz)) in self.spec.relics.iter().enumerate().take(count) {
            if self.session.is_relic_collected(idx) {
                continue;
            }
            let floor_y = self
                .spec
                .floor_y_q8(gx as i32, gz as i32)
                .unwrap_or(STEP_Y_Q8);
            let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
            GoldenRelic {
                center: Vec3::new(cx, floor_y + 92 + bob, cz),
                spin,
            }
            .project_onto(cam, cache);
        }
    }
}

/// Flickering temple brazier flame pyramid.
#[derive(Clone, Copy)]
struct TempleTorch {
    cx: i32,
    cz: i32,
    base_y: i32,
    flicker: i32,
}

impl TempleTorch {
    fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let tip = Vec3::new(self.cx, self.base_y + 58 + self.flicker, self.cz);
        let r = 24;
        let b0 = Vec3::new(self.cx - r, self.base_y, self.cz - r);
        let b1 = Vec3::new(self.cx + r, self.base_y, self.cz - r);
        let b2 = Vec3::new(self.cx + r, self.base_y, self.cz + r);
        let b3 = Vec3::new(self.cx - r, self.base_y, self.cz + r);
        cam.project_tri(
            cache,
            [b0, b1, tip],
            FaceMaterial::two_sided((0xFF, 0x9E, 0x24), 300),
        );
        cam.project_tri(
            cache,
            [b1, b2, tip],
            FaceMaterial::two_sided((0xFF, 0x6E, 0x1A), 280),
        );
        cam.project_tri(
            cache,
            [b2, b3, tip],
            FaceMaterial::two_sided((0xFF, 0xB8, 0x38), 310),
        );
        cam.project_tri(
            cache,
            [b3, b0, tip],
            FaceMaterial::two_sided((0xFF, 0x82, 0x20), 290),
        );
    }
}

/// Collection of flickering temple braziers/torches in the active chamber.
#[derive(Clone, Copy)]
pub(crate) struct ChamberTorches<'a> {
    session: &'a TombBadgerSession,
    spec: &'a ChamberSpec,
}

impl<'a> ChamberTorches<'a> {
    pub(crate) const fn new(session: &'a TombBadgerSession, spec: &'a ChamberSpec) -> Self {
        Self { session, spec }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let count = (self.spec.torch_count as usize).min(MAX_TORCHES);
        let flicker = sin_q8((self.session.tick().wrapping_mul(17)) as u8) >> 4;

        for &(gx, gz) in self.spec.torches.iter().take(count) {
            let floor_y = self
                .spec
                .floor_y_q8(gx as i32, gz as i32)
                .unwrap_or(STEP_Y_Q8);
            let (cx, cz) = ChamberSpec::cell_center_xz(gx, gz);
            TempleTorch {
                cx,
                cz,
                base_y: floor_y + 92,
                flicker,
            }
            .project_onto(cam, cache);
        }
    }
}

/// Patrolling low-poly 3D Stone Scarab guardian.
#[derive(Clone, Copy)]
struct ScarabGuardian {
    pos: Vec3,
    yaw: u8,
}

impl ScarabGuardian {
    fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        // Crimson-obsidian armored beetle shell + glowing amber core.
        ShadedBox::new(
            Vec3::new(self.pos.x, self.pos.y + 36, self.pos.z),
            Vec3::new(42, 26, 48),
            self.yaw,
            (0x9E, 0x26, 0x36),
        )
        .project_onto(cam, cache);
        ShadedBox::new(
            Vec3::new(self.pos.x, self.pos.y + 66, self.pos.z),
            Vec3::new(18, 12, 22),
            self.yaw,
            (0xFF, 0xB4, 0x28),
        )
        .project_onto(cam, cache);
    }
}

/// Active Stone Scarab guardians in the current chamber.
#[derive(Clone, Copy)]
pub(crate) struct ChamberGuardians<'a> {
    session: &'a TombBadgerSession,
}

impl<'a> ChamberGuardians<'a> {
    pub(crate) const fn new(session: &'a TombBadgerSession) -> Self {
        Self { session }
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        for idx in 0..MAX_GUARDIANS {
            let Some((gx, gy, gz, yaw)) = self.session.guardian_pose(idx) else {
                continue;
            };
            ScarabGuardian {
                pos: Vec3::new(gx, gy, gz),
                yaw,
            }
            .project_onto(cam, cache);
        }
    }
}

/// Airborne Relic Spark projectile bolt fired by the Badger adventurer.
#[derive(Clone, Copy)]
pub(crate) struct RelicSpark {
    pos: Vec3,
}

impl RelicSpark {
    pub(crate) const fn from_session(session: &TombBadgerSession) -> Option<Self> {
        let Some((sx, sy, sz)) = session.spark_pos() else {
            return None;
        };
        Some(Self {
            pos: Vec3::new(sx, sy, sz),
        })
    }

    pub(crate) fn project_onto(self, cam: &Camera, cache: &mut SceneCache) {
        let r = 18;
        let Vec3 {
            x: sx,
            y: sy,
            z: sz,
        } = self.pos;
        let top = Vec3::new(sx, sy + r, sz);
        let bot = Vec3::new(sx, sy - r, sz);
        let left = Vec3::new(sx - r, sy, sz);
        let right = Vec3::new(sx + r, sy, sz);
        cam.project_tri(
            cache,
            [left, right, top],
            FaceMaterial::two_sided((0x54, 0xF4, 0xFF), 320),
        );
        cam.project_tri(
            cache,
            [right, left, bot],
            FaceMaterial::two_sided((0xFF, 0xF2, 0x7A), 320),
        );
    }
}
