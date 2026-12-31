//! Deterministic 3D alpine mountain courses, rolling hill/curve geometry, and active obstacle
//! window for `badger-alpine` (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_compositor::Color;

use crate::math::{sin_q8, Rng, Q8_ONE};

/// Maximum simultaneously tracked objects ahead of the skier (tiny stack footprint!).
pub const MAX_OBJECTS: usize = 28;

/// Maximum draw distance ahead of the skier in meters (`Q8` = `DRAW_DISTANCE_M << 8`).
pub const DRAW_DISTANCE_M: i32 = 120;
/// Half-width of the groomed alpine piste in `Q8` world units (`±384` = `±1.5` piste units).
pub const PISTE_HALF_WIDTH_Q8: i32 = 384;
/// Hard outer tree-line boundary in `Q8` world units (`±640`).
pub const OUTER_WALL_Q8: i32 = 640;

/// Built-in alpine downhill courses with escalating length, steepness, and obstacle density.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourseId {
    /// Course 1: Wide sunlit powder ridge, forgiving curves (`1500 m`).
    BadgerRidge,
    /// Course 2: Steeper icy glacier descent with tighter slalom lines (`2000 m`).
    GlacierRun,
    /// Course 3: Black-diamond alpine summit with blistering speed & dense pines (`2500 m`).
    YetiSummit,
}

impl CourseId {
    /// Ordered list of all 3 alpine courses.
    pub const ALL: [Self; 3] = [Self::BadgerRidge, Self::GlacierRun, Self::YetiSummit];

    /// English display title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::BadgerRidge => "BADGER RIDGE",
            Self::GlacierRun => "GLACIER RUN",
            Self::YetiSummit => "YETI SUMMIT",
        }
    }

    /// Total downhill distance from start gate to finish arch in meters.
    #[must_use]
    pub const fn length_m(self) -> i32 {
        match self {
            Self::BadgerRidge => 1_500,
            Self::GlacierRun => 2_000,
            Self::YetiSummit => 2_500,
        }
    }

    /// Base starting cruise speed (`Q8` meters per second; `12 << 8` ≈ 43 km/h).
    #[must_use]
    pub const fn start_speed_q8(self) -> i32 {
        match self {
            Self::BadgerRidge => 14 * Q8_ONE,
            Self::GlacierRun => 16 * Q8_ONE,
            Self::YetiSummit => 18 * Q8_ONE,
        }
    }

    /// Maximum natural downhill speed near the finish line (`Q8` m/s) before aero tuck bonus.
    #[must_use]
    pub const fn finish_cruise_speed_q8(self) -> i32 {
        match self {
            Self::BadgerRidge => 29 * Q8_ONE,
            Self::GlacierRun => 34 * Q8_ONE,
            Self::YetiSummit => 39 * Q8_ONE,
        }
    }

    /// Extra top speed unlocked while holding aero tuck (Hocke) (`Q8` m/s).
    #[must_use]
    pub const fn tuck_bonus_q8(self) -> i32 {
        match self {
            Self::BadgerRidge => 7 * Q8_ONE,
            Self::GlacierRun => 8 * Q8_ONE,
            Self::YetiSummit => 9 * Q8_ONE,
        }
    }

    /// Deterministic PRNG seed for spawning this course's obstacles.
    #[must_use]
    pub const fn seed(self) -> u32 {
        match self {
            Self::BadgerRidge => 0xBA01_2026,
            Self::GlacierRun => 0xBA02_7788,
            Self::YetiSummit => 0xBA03_99CC,
        }
    }

    /// Advances to the next steeper mountain (wrapping after Yeti Summit).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::BadgerRidge => Self::GlacierRun,
            Self::GlacierRun => Self::YetiSummit,
            Self::YetiSummit => Self::BadgerRidge,
        }
    }

    /// Sky zenith & horizon tint palette for this alpine course.
    #[must_use]
    pub const fn sky_colors(self) -> (Color, Color, Color) {
        match self {
            Self::BadgerRidge => (
                Color::rgb(0x16, 0x52, 0xB8),
                Color::rgb(0x8A, 0xCC, 0xF8),
                Color::rgb(0xE8, 0xF4, 0xFF),
            ),
            Self::GlacierRun => (
                Color::rgb(0x10, 0x3C, 0x94),
                Color::rgb(0x6C, 0xBA, 0xEC),
                Color::rgb(0xDC, 0xF0, 0xFF),
            ),
            Self::YetiSummit => (
                Color::rgb(0x18, 0x24, 0x62),
                Color::rgb(0x88, 0x74, 0xB8),
                Color::rgb(0xF6, 0xC8, 0xB4),
            ),
        }
    }

    /// Curvature of the piste at downhill position `z_m` (meters), in signed `Q8` lateral pull.
    #[must_use]
    pub const fn curve_at(self, z_m: i32) -> i32 {
        // Keep the first 60 m and final 70 m straight for a clean start and finish sprint.
        let len = self.length_m();
        if z_m < 60 || z_m > len - 70 {
            return 0;
        }
        let (freq_a, freq_b, amp) = match self {
            Self::BadgerRidge => (3, 7, 130),
            Self::GlacierRun => (4, 9, 175),
            Self::YetiSummit => (5, 11, 220),
        };
        let a = sin_q8((z_m * freq_a) >> 3);
        let b = sin_q8((z_m * freq_b) >> 4);
        ((a * 2 + b) * amp) / (3 * Q8_ONE)
    }

    /// Vertical hill pitch/grade at downhill position `z_m` (meters), in signed pixels of horizon
    /// shift (`-18..=+18`; positive = cresting over a steep drop!).
    #[must_use]
    pub const fn hill_pitch_at(self, z_m: i32) -> i32 {
        let (freq, amp) = match self {
            Self::BadgerRidge => (5, 11),
            Self::GlacierRun => (6, 15),
            Self::YetiSummit => (7, 18),
        };
        let primary = sin_q8((z_m * freq) >> 3);
        let secondary = sin_q8((z_m * (freq + 4)) >> 4);
        ((primary * 2 + secondary) * amp) / (3 * Q8_ONE)
    }
}

/// Kind of 3D billboard object placed along the alpine slope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    /// Unused slot.
    Empty,
    /// Tall snow-dusted alpine spruce tree (solid hazard — cannot jump over).
    PineTree,
    /// Jagged snow-capped granite boulder (solid hazard — CAN jump over!).
    Boulder,
    /// Twin red/blue slalom gate poles with fluttering flags (ski between for points & boost!).
    SlalomGate,
    /// Blue-and-white striped alpine kicker ramp (launches skier airborne!).
    JumpRamp,
    /// Glazed cyan ice patch on the piste (boosts speed, reduces carving grip).
    IcePatch,
    /// Giant red-and-white checkered alpine finish arch spanning the piste.
    FinishArch,
}

/// Compact 16-byte 3D world object positioned on the alpine slope.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CourseObject {
    /// Object type (`Empty` if inactive).
    pub kind: ObjectKind,
    /// Downhill world coordinate in `Q8` meters (`z_m << 8`).
    pub z_q8: i32,
    /// Lateral position across the piste in `Q8` units (`0` = centerline, `±384` = piste edges).
    pub x_q8: i16,
    /// Half-width for gate corridor or collision width (`Q8`).
    pub half_w_q8: i16,
    /// Bitflags (`bit 0` = already triggered/scored/hit, `bit 1` = alternate red/blue gate color).
    pub flags: u8,
}

impl CourseObject {
    /// Empty inactive slot.
    pub const EMPTY: Self = Self {
        kind: ObjectKind::Empty,
        z_q8: 0,
        x_q8: 0,
        half_w_q8: 0,
        flags: 0,
    };

    /// Returns whether this slot holds an active object.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self.kind, ObjectKind::Empty)
    }

    /// Returns whether this object has already been scored/triggered.
    #[must_use]
    pub const fn is_triggered(self) -> bool {
        (self.flags & 1) != 0
    }

    /// Marks this object as triggered so it cannot double-score or double-hit.
    pub fn mark_triggered(&mut self) {
        self.flags |= 1;
    }

    /// Returns `true` for blue slalom gates, `false` for red slalom gates.
    #[must_use]
    pub const fn is_blue_gate(self) -> bool {
        (self.flags & 2) != 0
    }
}

/// Deterministic sliding-window spawner that populates obstacles, slalom gates, jump ramps,
/// ice patches, and the final finish arch ahead of the skier.
#[derive(Clone, Copy, Debug)]
pub struct CourseSpawner {
    course: CourseId,
    rng: Rng,
    next_spawn_m: i32,
    gate_index: u16,
    finish_spawned: bool,
}

impl CourseSpawner {
    /// Creates a fresh deterministic spawner for `course`.
    #[must_use]
    pub const fn new(course: CourseId) -> Self {
        Self {
            course,
            rng: Rng::new(course.seed()),
            next_spawn_m: 38,
            gate_index: 0,
            finish_spawned: false,
        }
    }

    /// Recycles passed objects behind `player_z_q8` and spawns upcoming objects up to
    /// `DRAW_DISTANCE_M` ahead of the skier.
    pub fn populate(&mut self, player_z_q8: i32, objects: &mut [CourseObject; MAX_OBJECTS]) {
        // 1. Recycle objects that have passed behind the camera.
        let cull_z = player_z_q8 - (8 * Q8_ONE);
        for obj in objects.iter_mut() {
            if obj.is_active() && obj.z_q8 < cull_z {
                *obj = CourseObject::EMPTY;
            }
        }

        let length_m = self.course.length_m();
        let horizon_m = (player_z_q8 >> 8) + DRAW_DISTANCE_M;

        // 2. Spawn finish arch once the skier comes within sight of the valley finish.
        if !self.finish_spawned && horizon_m >= length_m {
            if let Some(slot) = objects.iter_mut().find(|o| !o.is_active()) {
                *slot = CourseObject {
                    kind: ObjectKind::FinishArch,
                    z_q8: length_m * Q8_ONE,
                    x_q8: 0,
                    half_w_q8: PISTE_HALF_WIDTH_Q8 as i16,
                    flags: 0,
                };
                self.finish_spawned = true;
            }
        }

        // 3. Spawn obstacles, slalom gates, ramps, and ice patches up to `length_m - 42`.
        let spawn_limit_m = horizon_m.min(length_m - 42);
        while self.next_spawn_m <= spawn_limit_m {
            let z_m = self.next_spawn_m;
            // Progress 0..=100 drives rising obstacle density toward the finish line!
            let progress_pct = ((z_m * 100) / length_m.max(1)).clamp(0, 100);

            // Base spacing shrinks as you go faster & deeper down the mountain.
            let base_step = match self.course {
                CourseId::BadgerRidge => 26 - (progress_pct / 11),
                CourseId::GlacierRun => 23 - (progress_pct / 10),
                CourseId::YetiSummit => 20 - (progress_pct / 9),
            };
            let jitter = self.rng.next_range_i32(0, 6);
            self.next_spawn_m += base_step.max(10) + jitter;

            let roll = self.rng.next_bounded(100);
            let obj = if roll < 24 {
                // Slalom gate alternating red/blue slightly off-center for carving rhythm.
                self.gate_index = self.gate_index.wrapping_add(1);
                let side = if (self.gate_index & 1) == 0 { -1 } else { 1 };
                let x = (side * self.rng.next_range_i32(60, 210)) as i16;
                CourseObject {
                    kind: ObjectKind::SlalomGate,
                    z_q8: z_m * Q8_ONE,
                    x_q8: x,
                    half_w_q8: 112,
                    flags: if (self.gate_index & 1) == 0 { 0 } else { 2 },
                }
            } else if roll < 36 {
                // Jump ramp on the piste.
                let x = self.rng.next_range_i32(-220, 220) as i16;
                CourseObject {
                    kind: ObjectKind::JumpRamp,
                    z_q8: z_m * Q8_ONE,
                    x_q8: x,
                    half_w_q8: 72,
                    flags: 0,
                }
            } else if roll < 46 && !matches!(self.course, CourseId::BadgerRidge) {
                // Glazed ice patch on Glacier Run & Yeti Summit.
                let x = self.rng.next_range_i32(-200, 200) as i16;
                CourseObject {
                    kind: ObjectKind::IcePatch,
                    z_q8: z_m * Q8_ONE,
                    x_q8: x,
                    half_w_q8: 96,
                    flags: 0,
                }
            } else if roll < 74 {
                // Alpine pine tree on the piste.
                let x = self.rng.next_range_i32(-310, 310) as i16;
                CourseObject {
                    kind: ObjectKind::PineTree,
                    z_q8: z_m * Q8_ONE,
                    x_q8: x,
                    half_w_q8: 44,
                    flags: 0,
                }
            } else {
                // Granite alpine boulder (can be dodged OR jumped over!).
                let x = self.rng.next_range_i32(-290, 290) as i16;
                CourseObject {
                    kind: ObjectKind::Boulder,
                    z_q8: z_m * Q8_ONE,
                    x_q8: x,
                    half_w_q8: 48,
                    flags: 0,
                }
            };

            if let Some(slot) = objects.iter_mut().find(|o| !o.is_active()) {
                *slot = obj;
            } else {
                break;
            }

            // At high progress (> 45%), occasionally add a flanking pine tree on the opposite side
            // so the lower mountain feels fast, tight, and exhilarating!
            if progress_pct > 45
                && !matches!(obj.kind, ObjectKind::SlalomGate)
                && self.rng.next_bounded(100) < 42
            {
                let flank_x = if obj.x_q8 >= 0 {
                    self.rng.next_range_i32(-330, -140)
                } else {
                    self.rng.next_range_i32(140, 330)
                } as i16;
                if let Some(slot) = objects.iter_mut().find(|o| !o.is_active()) {
                    *slot = CourseObject {
                        kind: ObjectKind::PineTree,
                        z_q8: (z_m + 3) * Q8_ONE,
                        x_q8: flank_x,
                        half_w_q8: 44,
                        flags: 0,
                    };
                }
            }
        }
    }
}
