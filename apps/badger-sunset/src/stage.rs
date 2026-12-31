//! 5-tier branching OutRun-style stage pyramid, biome palettes, procedural curves & rolling hills,
//! roadside props, and NPC traffic definitions for `badger-sunset` (`#![no_std]`,
//! `#![forbid(unsafe_code)]`, zero-heap, zero-float).

use badger_compositor::Color;

use crate::math::{cos_q8, sin_q8, Q8_ONE};

/// Maximum simultaneous roadside billboard props tracked in the rolling draw window.
pub const MAX_PROPS: usize = 48;
/// Maximum simultaneous NPC traffic cars on the highway.
pub const MAX_TRAFFIC: usize = 10;
/// Forward visibility distance in meters for props and traffic.
pub const DRAW_DISTANCE_M: i32 = 165;
/// Length of each individual stage in meters before the Checkpoint / Goal arch.
pub const STAGE_LENGTH_M: i32 = 1_100;
/// Distance before the end of a non-final stage where the highway splits into Left/Right forks.
pub const FORK_ZONE_M: i32 = 170;
/// Half-width of the normal 3-lane highway in Q8 world units (`~4.5 m`).
pub const ROAD_HALF_WIDTH_Q8: i32 = 1_152;
/// Maximum off-road shoulder lateral clamp in Q8 world units.
pub const OUTER_SHOULDER_Q8: i32 = 2_350;
/// Number of tiers in the branching stage pyramid (`Tier 1..=Tier 5`).
pub const TOTAL_TIERS: u8 = 5;

/// Visual biome theme controlling sky, OutRun sun/moon, parallax horizon, ground, and props.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiomeKind {
    /// Golden-pink Miami coastal sunset with striped sun, ocean shimmer, and palms.
    Coast,
    /// Terracotta desert canyon with mesas, warm amber sunset, and cacti/rocks.
    Canyon,
    /// Art Deco tropical palm boulevard with turquoise sea and vivid coral sky.
    Palms,
    /// Amber rolling countryside hills with cypress trees and golden horizon.
    Valley,
    /// Midnight synthwave metropolis with neon skyline, cyan/magenta curbs, and streetlamps.
    NeonNight,
    /// High-altitude twilight pine pass with purple peaks and steep hill crests.
    AlpinePass,
    /// Dramatic volcanic twilight gorge with crimson sky and obsidian cliffs.
    Volcanic,
}

/// Complete color palette for a [`BiomeKind`].
#[derive(Clone, Copy, Debug)]
pub struct BiomePalette {
    pub sky_top: Color,
    pub sky_mid: Color,
    pub sky_bot: Color,
    pub sun_top: Color,
    pub sun_bot: Color,
    pub has_stars: bool,
    pub horizon_far: Color,
    pub horizon_near: Color,
    pub ground_light: Color,
    pub ground_dark: Color,
    pub curb_a: Color,
    pub curb_b: Color,
    pub road_light: Color,
    pub road_dark: Color,
    pub lane_mark: Color,
}

impl BiomeKind {
    /// Returns the retro 80s arcade color palette for this biome.
    #[must_use]
    pub const fn palette(self) -> BiomePalette {
        match self {
            Self::Coast => BiomePalette {
                sky_top: Color::rgb(0x18, 0x0C, 0x36),
                sky_mid: Color::rgb(0xA8, 0x2E, 0x64),
                sky_bot: Color::rgb(0xFF, 0xAE, 0x42),
                sun_top: Color::rgb(0xFF, 0xF0, 0x68),
                sun_bot: Color::rgb(0xFF, 0x3C, 0x64),
                has_stars: false,
                horizon_far: Color::rgb(0x4C, 0x1E, 0x58),
                horizon_near: Color::rgb(0x16, 0x5C, 0x94),
                ground_light: Color::rgb(0xEE, 0xC8, 0x7A),
                ground_dark: Color::rgb(0xDC, 0xB0, 0x64),
                curb_a: Color::rgb(0xF0, 0x32, 0x38),
                curb_b: Color::rgb(0xF8, 0xF4, 0xEE),
                road_light: Color::rgb(0x52, 0x50, 0x5C),
                road_dark: Color::rgb(0x46, 0x44, 0x50),
                lane_mark: Color::rgb(0xF8, 0xE2, 0x9C),
            },
            Self::Palms => BiomePalette {
                sky_top: Color::rgb(0x14, 0x20, 0x58),
                sky_mid: Color::rgb(0xD2, 0x46, 0x78),
                sky_bot: Color::rgb(0xFF, 0xC8, 0x64),
                sun_top: Color::rgb(0xFF, 0xF6, 0x82),
                sun_bot: Color::rgb(0xFF, 0x5E, 0x52),
                has_stars: false,
                horizon_far: Color::rgb(0x5E, 0x2A, 0x6C),
                horizon_near: Color::rgb(0x1A, 0x8A, 0x9C),
                ground_light: Color::rgb(0x36, 0xAA, 0x62),
                ground_dark: Color::rgb(0x28, 0x92, 0x52),
                curb_a: Color::rgb(0xFF, 0x48, 0x7C),
                curb_b: Color::rgb(0xFC, 0xFC, 0xF8),
                road_light: Color::rgb(0x4E, 0x52, 0x60),
                road_dark: Color::rgb(0x42, 0x46, 0x54),
                lane_mark: Color::rgb(0xFF, 0xFA, 0xE0),
            },
            Self::Canyon => BiomePalette {
                sky_top: Color::rgb(0x24, 0x10, 0x34),
                sky_mid: Color::rgb(0xC6, 0x48, 0x32),
                sky_bot: Color::rgb(0xFF, 0xBE, 0x58),
                sun_top: Color::rgb(0xFF, 0xEC, 0x78),
                sun_bot: Color::rgb(0xF0, 0x4E, 0x26),
                has_stars: false,
                horizon_far: Color::rgb(0x7C, 0x30, 0x28),
                horizon_near: Color::rgb(0x9E, 0x44, 0x2A),
                ground_light: Color::rgb(0xD4, 0x76, 0x42),
                ground_dark: Color::rgb(0xBA, 0x60, 0x32),
                curb_a: Color::rgb(0xF4, 0xA8, 0x2C),
                curb_b: Color::rgb(0xF6, 0xEC, 0xD8),
                road_light: Color::rgb(0x56, 0x4C, 0x4E),
                road_dark: Color::rgb(0x48, 0x40, 0x42),
                lane_mark: Color::rgb(0xFF, 0xD4, 0x58),
            },
            Self::Valley => BiomePalette {
                sky_top: Color::rgb(0x1E, 0x2E, 0x68),
                sky_mid: Color::rgb(0x76, 0x5C, 0x9C),
                sky_bot: Color::rgb(0xFF, 0xCA, 0x7C),
                sun_top: Color::rgb(0xFF, 0xF4, 0x98),
                sun_bot: Color::rgb(0xFF, 0x8E, 0x44),
                has_stars: false,
                horizon_far: Color::rgb(0x48, 0x44, 0x72),
                horizon_near: Color::rgb(0x3C, 0x68, 0x46),
                ground_light: Color::rgb(0x5C, 0xA4, 0x44),
                ground_dark: Color::rgb(0x4A, 0x8C, 0x36),
                curb_a: Color::rgb(0xE8, 0x36, 0x34),
                curb_b: Color::rgb(0xF4, 0xF2, 0xE8),
                road_light: Color::rgb(0x50, 0x52, 0x5A),
                road_dark: Color::rgb(0x44, 0x46, 0x4E),
                lane_mark: Color::rgb(0xF4, 0xF0, 0xDC),
            },
            Self::NeonNight => BiomePalette {
                sky_top: Color::rgb(0x06, 0x06, 0x16),
                sky_mid: Color::rgb(0x14, 0x0C, 0x32),
                sky_bot: Color::rgb(0x4A, 0x12, 0x5A),
                sun_top: Color::rgb(0x40, 0xF4, 0xFF),
                sun_bot: Color::rgb(0xFF, 0x28, 0x9C),
                has_stars: true,
                horizon_far: Color::rgb(0x18, 0x12, 0x38),
                horizon_near: Color::rgb(0x22, 0x16, 0x4C),
                ground_light: Color::rgb(0x1C, 0x14, 0x3A),
                ground_dark: Color::rgb(0x14, 0x0E, 0x2C),
                curb_a: Color::rgb(0x00, 0xE8, 0xFF),
                curb_b: Color::rgb(0xFF, 0x2E, 0xA8),
                road_light: Color::rgb(0x2A, 0x28, 0x3E),
                road_dark: Color::rgb(0x22, 0x20, 0x34),
                lane_mark: Color::rgb(0x46, 0xF0, 0xFF),
            },
            Self::AlpinePass => BiomePalette {
                sky_top: Color::rgb(0x10, 0x16, 0x3C),
                sky_mid: Color::rgb(0x52, 0x34, 0x74),
                sky_bot: Color::rgb(0xF0, 0x92, 0x6E),
                sun_top: Color::rgb(0xFF, 0xE6, 0x94),
                sun_bot: Color::rgb(0xEC, 0x5C, 0x58),
                has_stars: true,
                horizon_far: Color::rgb(0x36, 0x2C, 0x5C),
                horizon_near: Color::rgb(0x26, 0x48, 0x42),
                ground_light: Color::rgb(0x3A, 0x6C, 0x48),
                ground_dark: Color::rgb(0x2E, 0x58, 0x3A),
                curb_a: Color::rgb(0xEC, 0x38, 0x38),
                curb_b: Color::rgb(0xEE, 0xF2, 0xFA),
                road_light: Color::rgb(0x48, 0x4C, 0x58),
                road_dark: Color::rgb(0x3C, 0x40, 0x4C),
                lane_mark: Color::rgb(0xF4, 0xEC, 0xC8),
            },
            Self::Volcanic => BiomePalette {
                sky_top: Color::rgb(0x12, 0x06, 0x18),
                sky_mid: Color::rgb(0x6E, 0x16, 0x2A),
                sky_bot: Color::rgb(0xFF, 0x6E, 0x28),
                sun_top: Color::rgb(0xFF, 0xD2, 0x48),
                sun_bot: Color::rgb(0xE8, 0x22, 0x24),
                has_stars: true,
                horizon_far: Color::rgb(0x32, 0x10, 0x1E),
                horizon_near: Color::rgb(0x46, 0x18, 0x22),
                ground_light: Color::rgb(0x4E, 0x30, 0x34),
                ground_dark: Color::rgb(0x3E, 0x24, 0x2A),
                curb_a: Color::rgb(0xFF, 0x62, 0x24),
                curb_b: Color::rgb(0xF2, 0xD8, 0xA8),
                road_light: Color::rgb(0x38, 0x32, 0x3C),
                road_dark: Color::rgb(0x2E, 0x28, 0x32),
                lane_mark: Color::rgb(0xFF, 0xA4, 0x44),
            },
        }
    }

    /// Primary roadside prop kind spawned along this biome's highway shoulders.
    #[must_use]
    pub const fn primary_prop(self) -> PropKind {
        match self {
            Self::Coast | Self::Palms => PropKind::PalmTree,
            Self::Canyon => PropKind::Cactus,
            Self::Valley | Self::AlpinePass => PropKind::PineTree,
            Self::NeonNight => PropKind::StreetLamp,
            Self::Volcanic => PropKind::CanyonRock,
        }
    }

    /// Secondary roadside prop kind mixed in for visual variety.
    #[must_use]
    pub const fn secondary_prop(self) -> PropKind {
        match self {
            Self::Coast | Self::Palms => PropKind::NeonBillboard,
            Self::Canyon | Self::Volcanic => PropKind::CanyonRock,
            Self::Valley => PropKind::NeonBillboard,
            Self::NeonNight => PropKind::NeonBillboard,
            Self::AlpinePass => PropKind::CanyonRock,
        }
    }
}

/// Unique node in the 5-tier branching OutRun pyramid (`tier: 0..5`, `col: 0..=tier`).
///
/// ```text
/// Tier 0:                 [0,0] Sunset Beach
///                        /                  \
/// Tier 1:         [1,0] Palms            [1,1] Canyon
///                /           \          /            \
/// Tier 2:   [2,0] Cliffs  [2,1] Valley    [2,2] Dunes
///           /        \    /        \      /          \
/// Tier 3: [3,0]Harb [3,1]Pine  [3,2]Neon    [3,3]Gorge
///         /     \   /     \    /     \      /         \
/// Tier 4: [A]   [B]       [C]        [D]             [E]
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StageNode {
    /// Pyramid tier (`0..=4`, displayed as `1..=5`).
    pub tier: u8,
    /// Horizontal branch index within the tier (`0..=tier`).
    pub col: u8,
}

impl StageNode {
    /// Starting stage at the top of the pyramid (`Sunset Beach`).
    pub const START: Self = Self { tier: 0, col: 0 };

    /// Constructs a valid clamped [`StageNode`].
    #[must_use]
    pub const fn new(tier: u8, col: u8) -> Self {
        let t = if tier >= TOTAL_TIERS {
            TOTAL_TIERS - 1
        } else {
            tier
        };
        let c = if col > t { t } else { col };
        Self { tier: t, col: c }
    }

    /// Returns `true` when this node is a Tier-5 finale stage (`Goal A..E`).
    #[must_use]
    pub const fn is_final(self) -> bool {
        self.tier + 1 >= TOTAL_TIERS
    }

    /// Returns the Left branch successor (easier/scenic route), or `None` on final tier.
    #[must_use]
    pub const fn left_next(self) -> Option<Self> {
        if self.is_final() {
            None
        } else {
            Some(Self::new(self.tier + 1, self.col))
        }
    }

    /// Returns the Right branch successor (faster/harder route), or `None` on final tier.
    #[must_use]
    pub const fn right_next(self) -> Option<Self> {
        if self.is_final() {
            None
        } else {
            Some(Self::new(self.tier + 1, self.col + 1))
        }
    }

    /// Goal letter (`'A'..='E'`) for final-tier stages, or stage number label.
    #[must_use]
    pub const fn goal_letter(self) -> char {
        match self.col {
            0 => 'A',
            1 => 'B',
            2 => 'C',
            3 => 'D',
            _ => 'E',
        }
    }

    /// Short uppercase stage name for HUD sidebar & fork signs.
    #[must_use]
    pub const fn short_name(self) -> &'static str {
        match (self.tier, self.col) {
            (0, _) => "SUNSET BEACH",
            (1, 0) => "PALM BLVD",
            (1, _) => "RED CANYON",
            (2, 0) => "CORAL CLIFF",
            (2, 1) => "GOLD VALLEY",
            (2, _) => "DUNE RUN",
            (3, 0) => "HARBOR BAY",
            (3, 1) => "PINE PASS",
            (3, 2) => "NEON STRIP",
            (3, _) => "LAVA GORGE",
            (4, 0) => "GOAL A BAY",
            (4, 1) => "GOAL B PIER",
            (4, 2) => "GOAL C PEAK",
            (4, 3) => "GOAL D NEON",
            _ => "GOAL E DUNE",
        }
    }

    /// Visual biome for this stage node.
    #[must_use]
    pub const fn biome(self) -> BiomeKind {
        match (self.tier, self.col) {
            (0, _) => BiomeKind::Coast,
            (1, 0) => BiomeKind::Palms,
            (1, _) => BiomeKind::Canyon,
            (2, 0) => BiomeKind::Coast,
            (2, 1) => BiomeKind::Valley,
            (2, _) => BiomeKind::Canyon,
            (3, 0) => BiomeKind::Palms,
            (3, 1) => BiomeKind::AlpinePass,
            (3, 2) => BiomeKind::NeonNight,
            (3, _) => BiomeKind::Volcanic,
            (4, 0) => BiomeKind::Coast,
            (4, 1) => BiomeKind::Palms,
            (4, 2) => BiomeKind::AlpinePass,
            (4, 3) => BiomeKind::NeonNight,
            _ => BiomeKind::Volcanic,
        }
    }

    /// Stage difficulty factor (`1..=9`), increasing with tier and right-hand branches.
    #[must_use]
    pub const fn difficulty(self) -> u8 {
        1 + self.tier + self.col
    }

    /// Checkpoint time extension awarded upon completing this stage (seconds).
    #[must_use]
    pub const fn checkpoint_bonus_secs(self) -> u8 {
        match self.tier {
            0 => 32,
            1 => 30,
            2 => 28,
            _ => 26,
        }
    }

    /// Deterministic signed road curvature at `dist_m` within the stage (`-240..=240`).
    /// Straightens out inside the final fork zone so the player can cleanly pick Left or Right.
    #[must_use]
    pub fn curve_at(self, dist_m: i32) -> i32 {
        if dist_m <= 40 || dist_m >= STAGE_LENGTH_M - FORK_ZONE_M {
            return 0;
        }
        let seed_phase = (self.tier as i32 * 37 + self.col as i32 * 53) & 0xFF;
        let a1 = ((dist_m / 6 + seed_phase) & 0xFF) as u8;
        let a2 = ((dist_m / 13 + seed_phase * 2) & 0xFF) as u8;
        let base = (sin_q8(a1) * 65 + cos_q8(a2) * 35) / 100;
        let amp = 45 + (self.difficulty() as i32) * 14;
        // Smooth envelope fading out before the fork split.
        let fade_start = STAGE_LENGTH_M - FORK_ZONE_M - 80;
        let raw = (base * amp) >> 8;
        if dist_m > fade_start {
            let rem = (STAGE_LENGTH_M - FORK_ZONE_M - dist_m).max(0);
            (raw * rem) / 80
        } else {
            raw
        }
    }

    /// Deterministic rolling hill slope at `dist_m` (`-160..=160`), modulating horizon pitch.
    #[must_use]
    pub fn hill_slope_at(self, dist_m: i32) -> i32 {
        let seed_phase = (self.tier as i32 * 41 + self.col as i32 * 29) & 0xFF;
        let a1 = ((dist_m / 5 + seed_phase) & 0xFF) as u8;
        let a2 = ((dist_m / 11 + seed_phase) & 0xFF) as u8;
        let raw = (sin_q8(a1) * 70 + cos_q8(a2) * 30) / 100;
        let amp = match self.biome() {
            BiomeKind::AlpinePass | BiomeKind::Volcanic => 145,
            BiomeKind::Canyon | BiomeKind::Valley => 115,
            _ => 85,
        };
        (raw * amp) >> 8
    }

    /// Half-width of the central fork divider island at `dist_m` (`0` outside the fork zone).
    #[must_use]
    pub const fn fork_gap_q8(self, dist_m: i32) -> i32 {
        if self.is_final() {
            return 0;
        }
        let fork_start = STAGE_LENGTH_M - FORK_ZONE_M;
        if dist_m <= fork_start {
            return 0;
        }
        let progress = dist_m - fork_start;
        let clamped = if progress > FORK_ZONE_M {
            FORK_ZONE_M
        } else {
            progress
        };
        (clamped * 720) / FORK_ZONE_M
    }
}

/// Visual kind of a roadside billboard prop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PropKind {
    Empty = 0,
    PalmTree = 1,
    Cactus = 2,
    PineTree = 3,
    CanyonRock = 4,
    NeonBillboard = 5,
    StreetLamp = 6,
    ForkSign = 7,
    CheckpointArch = 8,
    GoalArch = 9,
}

/// Compact 8-byte roadside billboard object.
#[derive(Clone, Copy, Debug)]
pub struct RoadProp {
    /// World Z position in Q8 meters within the current stage.
    pub z_q8: i32,
    /// Lateral world X offset in Q8 units from road center.
    pub x_q8: i16,
    /// Prop archetype.
    pub kind: PropKind,
    /// Visual palette/sign variant.
    pub variant: u8,
}

impl RoadProp {
    /// Empty inactive prop slot.
    pub const EMPTY: Self = Self {
        z_q8: 0,
        x_q8: 0,
        kind: PropKind::Empty,
        variant: 0,
    };

    /// Returns `true` if this slot holds an active prop.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self.kind, PropKind::Empty)
    }

    /// Returns `true` if colliding with this prop triggers a roadside bump/spinout.
    #[must_use]
    pub const fn is_solid(self) -> bool {
        matches!(
            self.kind,
            PropKind::PalmTree
                | PropKind::Cactus
                | PropKind::PineTree
                | PropKind::CanyonRock
                | PropKind::NeonBillboard
                | PropKind::StreetLamp
        )
    }
}

/// NPC traffic vehicle silhouette archetype.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CarKind {
    Empty = 0,
    Compact = 1,
    Coupe = 2,
    Van = 3,
}

/// Compact 12-byte NPC traffic vehicle cruising along the highway.
#[derive(Clone, Copy, Debug)]
pub struct TrafficCar {
    /// World Z position in Q8 meters within the current stage.
    pub z_q8: i32,
    /// Lateral X position in Q8 units (`-ROAD_HALF_WIDTH_Q8..=ROAD_HALF_WIDTH_Q8`).
    pub x_q8: i16,
    /// Forward cruising speed in Q8 m/tick.
    pub speed_q8: i16,
    /// Vehicle silhouette kind.
    pub kind: CarKind,
    /// Chassis paint index (`0..5`).
    pub color_idx: u8,
    /// Non-zero once the player has cleanly overtaken this car for bonus points.
    pub overtaken: u8,
    /// Lane index (`-1`, `0`, `+1`).
    pub lane: i8,
}

impl TrafficCar {
    /// Empty inactive traffic slot.
    pub const EMPTY: Self = Self {
        z_q8: 0,
        x_q8: 0,
        speed_q8: 0,
        kind: CarKind::Empty,
        color_idx: 0,
        overtaken: 0,
        lane: 0,
    };

    /// Returns `true` if this slot holds an active traffic vehicle.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self.kind, CarKind::Empty)
    }
}

/// Returns the lane center X in Q8 units for lane index `-1` (left), `0` (center), `+1` (right).
#[must_use]
pub const fn lane_center_q8(lane: i8) -> i16 {
    match lane {
        -1 => -640,
        1 => 640,
        _ => 0,
    }
}

/// Deterministic distance in Q8 meters for a stage's checkpoint / goal arch.
#[must_use]
pub const fn stage_end_z_q8() -> i32 {
    STAGE_LENGTH_M * Q8_ONE
}
