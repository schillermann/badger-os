//! Handcrafted Tomb Raider 1 inspired 3D temple chambers on a compact block-elevation grid
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap).

use crate::math::Q8_ONE;

/// Grid width in 1-meter world blocks (`X` axis).
pub const GRID_W: usize = 9;
/// Grid depth in 1-meter world blocks (`Z` axis, increasing forward into the temple).
pub const GRID_D: usize = 11;

/// Vertical height of one elevation unit (`0.5` world blocks = `128` Q8 units).
pub const STEP_Y_Q8: i32 = Q8_ONE / 2;
/// Cell value encoding a deep chasm / spike-lava pit.
pub const CELL_PIT: u8 = 0;
/// Cell value encoding a full-height solid temple wall / pillar.
pub const CELL_WALL: u8 = 7;

/// Maximum levers/switches per chamber.
pub const MAX_LEVERS: usize = 2;
/// Maximum collectible golden relics per chamber.
pub const MAX_RELICS: usize = 3;
/// Maximum flickering braziers/torches per chamber.
pub const MAX_TORCHES: usize = 4;
/// Maximum patrolling stone guardians per chamber.
pub const MAX_GUARDIANS: usize = 2;

/// Selectable 3D temple chambers in escalating adventure order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChamberId {
    /// Chamber 1: Warm sandstone temple hall with stepped ledges, central pit, and 1 lever.
    SunkenAtrium = 0,
    /// Chamber 2: Mossy vertical pillar chasm requiring running leaps and ledge-grabs.
    PillarHall = 1,
    /// Chamber 3: Obsidian & gold multi-tier pyramid vault guarded by twin Stone Scarabs.
    SanctuaryVault = 2,
}

impl ChamberId {
    /// All chambers in campaign order.
    pub const ALL: [Self; 3] = [Self::SunkenAtrium, Self::PillarHall, Self::SanctuaryVault];

    /// Next chamber in the temple campaign, wrapping back to the first after the finale.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::SunkenAtrium => Self::PillarHall,
            Self::PillarHall => Self::SanctuaryVault,
            Self::SanctuaryVault => Self::SunkenAtrium,
        }
    }

    /// Short uppercase chamber title for HUD and previews.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SunkenAtrium => "SUNKEN ATRIUM",
            Self::PillarHall => "PILLAR HALL",
            Self::SanctuaryVault => "SANCTUARY VAULT",
        }
    }

    /// Static chamber descriptor.
    #[must_use]
    pub const fn spec(self) -> &'static ChamberSpec {
        match self {
            Self::SunkenAtrium => &SUNKEN_ATRIUM,
            Self::PillarHall => &PILLAR_HALL,
            Self::SanctuaryVault => &SANCTUARY_VAULT,
        }
    }
}

/// Static patrol definition for a Stone Scarab guardian.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuardianSpawn {
    /// Starting grid X.
    pub gx: u8,
    /// Starting grid Z.
    pub gz: u8,
    /// Patrol half-span along X in Q8 units (0 if patrolling along Z).
    pub span_x_q8: i16,
    /// Patrol half-span along Z in Q8 units.
    pub span_z_q8: i16,
}

impl GuardianSpawn {
    /// Empty / unused guardian slot.
    pub const NONE: Self = Self {
        gx: 0,
        gz: 0,
        span_x_q8: 0,
        span_z_q8: 0,
    };

    /// Whether this spawn slot is active.
    #[must_use]
    pub const fn is_active(self) -> bool {
        self.gx != 0 || self.gz != 0
    }
}

/// Atmospheric RGB palette for a temple chamber.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChamberPalette {
    /// Deep vault ceiling background top.
    pub sky_top: (u8, u8, u8),
    /// Cavern horizon / fog color.
    pub fog: (u8, u8, u8),
    /// Primary floor stone color (checker A).
    pub floor_a: (u8, u8, u8),
    /// Secondary floor stone color (checker B) for crisp 3D depth perception.
    pub floor_b: (u8, u8, u8),
    /// Raised ledge & wall stone color.
    pub wall: (u8, u8, u8),
    /// Bright trim color along climbable ledge tops and temple rims.
    pub trim: (u8, u8, u8),
    /// Pit glow color (lava / ancient chasm mist).
    pub pit: (u8, u8, u8),
}

/// Immutable descriptor for one 3D temple chamber.
pub struct ChamberSpec {
    /// Elevation grid indexed `[gz][gx]`: `0` = pit, `1..=5` = walkable height, `7` = solid wall.
    pub cells: [[u8; GRID_W]; GRID_D],
    /// Player spawn cell `(gx, gz)`.
    pub spawn: (u8, u8),
    /// Initial facing yaw (`0` = +Z north into temple).
    pub spawn_yaw: u8,
    /// Exit stone gate cell `(gx, gz)` (blocks entry until all levers are pulled).
    pub gate: (u8, u8),
    /// Active lever count (`1..=MAX_LEVERS`).
    pub lever_count: u8,
    /// Lever cell coordinates `(gx, gz)`.
    pub levers: [(u8, u8); MAX_LEVERS],
    /// Active golden relic count (`1..=MAX_RELICS`).
    pub relic_count: u8,
    /// Relic cell coordinates `(gx, gz)`.
    pub relics: [(u8, u8); MAX_RELICS],
    /// Active torch/brazier count (`1..=MAX_TORCHES`).
    pub torch_count: u8,
    /// Brazier cell coordinates `(gx, gz)`.
    pub torches: [(u8, u8); MAX_TORCHES],
    /// Active guardian count (`0..=MAX_GUARDIANS`).
    pub guardian_count: u8,
    /// Patrolling guardian definitions.
    pub guardians: [GuardianSpawn; MAX_GUARDIANS],
    /// Chamber color & fog palette.
    pub palette: ChamberPalette,
}

impl ChamberSpec {
    /// Returns the cell code at `(gx, gz)`, treating out-of-bounds as solid wall.
    #[inline]
    #[must_use]
    pub const fn cell(&self, gx: i32, gz: i32) -> u8 {
        if gx < 0 || gz < 0 || gx >= GRID_W as i32 || gz >= GRID_D as i32 {
            CELL_WALL
        } else {
            self.cells[gz as usize][gx as usize]
        }
    }

    /// Returns the walkable floor height in Q8 units, or `None` for solid walls and pits.
    #[inline]
    #[must_use]
    pub const fn floor_y_q8(&self, gx: i32, gz: i32) -> Option<i32> {
        let c = self.cell(gx, gz);
        if c == CELL_PIT || c >= CELL_WALL {
            None
        } else {
            Some((c as i32) * STEP_Y_Q8)
        }
    }

    /// Returns the world-space center `(x_q8, z_q8)` of cell `(gx, gz)`.
    #[inline]
    #[must_use]
    pub const fn cell_center_xz(gx: u8, gz: u8) -> (i32, i32) {
        (
            (gx as i32) * Q8_ONE + Q8_ONE / 2,
            (gz as i32) * Q8_ONE + Q8_ONE / 2,
        )
    }
}

/// Chamber 1: **Sunken Atrium** — Classic Peru-style sandstone hall.
/// Enter at `(4, 1)`, climb stepped side ledges around the central chasm, pull the alcove lever
/// at `(7, 5)` to raise the stone gate at `(4, 9)`, and collect the two Golden Relics!
static SUNKEN_ATRIUM: ChamberSpec = ChamberSpec {
    cells: [
        // x: 0  1  2  3  4  5  6  7  8
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 0 (south entrance wall)
        [7, 2, 1, 1, 1, 1, 1, 2, 7], // z = 1 (spawn at 4,1)
        [7, 2, 1, 1, 1, 1, 1, 2, 7], // z = 2
        [7, 3, 2, 0, 0, 0, 2, 3, 7], // z = 3 (central sunken pit + side steps)
        [7, 3, 2, 0, 2, 0, 2, 3, 7], // z = 4 (center island pedestal!)
        [7, 3, 2, 0, 0, 0, 2, 3, 7], // z = 5 (right alcove lever at 7,5)
        [7, 2, 2, 2, 2, 2, 2, 2, 7], // z = 6 (upper terrace)
        [7, 7, 2, 3, 3, 3, 2, 7, 7], // z = 7 (temple stairs)
        [7, 7, 3, 3, 3, 3, 3, 7, 7], // z = 8 (gate ante-chamber)
        [7, 7, 7, 7, 3, 7, 7, 7, 7], // z = 9 (stone exit gate!)
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 10
    ],
    spawn: (4, 1),
    spawn_yaw: 0,
    gate: (4, 9),
    lever_count: 1,
    levers: [(7, 5), (0, 0)],
    relic_count: 2,
    relics: [(4, 4), (1, 5), (0, 0)],
    torch_count: 4,
    torches: [(2, 2), (6, 2), (2, 7), (6, 7)],
    guardian_count: 1,
    guardians: [
        GuardianSpawn {
            gx: 4,
            gz: 6,
            span_x_q8: 512,
            span_z_q8: 0,
        },
        GuardianSpawn::NONE,
    ],
    palette: ChamberPalette {
        sky_top: (0x10, 0x14, 0x24),
        fog: (0x1E, 0x1B, 0x26),
        floor_a: (0xB8, 0x92, 0x64),
        floor_b: (0x9C, 0x7A, 0x52),
        wall: (0x7E, 0x63, 0x46),
        trim: (0xD8, 0xB4, 0x78),
        pit: (0x36, 0x1A, 0x14),
    },
};

/// Chamber 2: **Pillar Hall** — Mossy ancient temple chasm with stepping pillars, running jumps,
/// and twin switches on opposite balconies.
static PILLAR_HALL: ChamberSpec = ChamberSpec {
    cells: [
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 0
        [7, 1, 1, 1, 1, 1, 1, 1, 7], // z = 1 (spawn at 4,1)
        [7, 2, 0, 0, 2, 0, 0, 2, 7], // z = 2 (pillar leap!)
        [7, 2, 0, 0, 2, 0, 0, 2, 7], // z = 3
        [7, 3, 2, 0, 0, 0, 2, 3, 7], // z = 4 (side balconies)
        [7, 3, 0, 0, 3, 0, 0, 3, 7], // z = 5 (high central pillar + side levers)
        [7, 2, 0, 0, 3, 0, 0, 2, 7], // z = 6
        [7, 2, 2, 3, 3, 3, 2, 2, 7], // z = 7 (north landing)
        [7, 7, 3, 4, 4, 4, 3, 7, 7], // z = 8 (elevated altar)
        [7, 7, 7, 7, 4, 7, 7, 7, 7], // z = 9 (exit gate)
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 10
    ],
    spawn: (4, 1),
    spawn_yaw: 0,
    gate: (4, 9),
    lever_count: 2,
    levers: [(1, 5), (7, 5)],
    relic_count: 3,
    relics: [(4, 5), (1, 3), (7, 3)],
    torch_count: 4,
    torches: [(2, 1), (6, 1), (2, 7), (6, 7)],
    guardian_count: 2,
    guardians: [
        GuardianSpawn {
            gx: 4,
            gz: 7,
            span_x_q8: 512,
            span_z_q8: 0,
        },
        GuardianSpawn {
            gx: 4,
            gz: 8,
            span_x_q8: 256,
            span_z_q8: 0,
        },
    ],
    palette: ChamberPalette {
        sky_top: (0x0C, 0x1A, 0x1E),
        fog: (0x16, 0x26, 0x28),
        floor_a: (0x6E, 0x8E, 0x7A),
        floor_b: (0x5A, 0x76, 0x66),
        wall: (0x44, 0x5C, 0x54),
        trim: (0x9E, 0xC4, 0xA2),
        pit: (0x14, 0x28, 0x34),
    },
};

/// Chamber 3: **Sanctuary Vault** — Obsidian and gold stepped pyramid chamber with lava moats
/// and twin Stone Scarab guardians defending the final exit portal.
static SANCTUARY_VAULT: ChamberSpec = ChamberSpec {
    cells: [
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 0
        [7, 1, 1, 1, 1, 1, 1, 1, 7], // z = 1 (spawn at 4,1)
        [7, 1, 0, 2, 2, 2, 0, 1, 7], // z = 2 (lava corners)
        [7, 2, 0, 2, 3, 2, 0, 2, 7], // z = 3 (stepped pyramid)
        [7, 2, 2, 3, 4, 3, 2, 2, 7], // z = 4 (summit block at 4,4!)
        [7, 2, 0, 3, 3, 3, 0, 2, 7], // z = 5
        [7, 3, 0, 0, 3, 0, 0, 3, 7], // z = 6 (bridge + twin switch towers)
        [7, 3, 3, 3, 4, 3, 3, 3, 7], // z = 7
        [7, 7, 4, 4, 4, 4, 4, 7, 7], // z = 8
        [7, 7, 7, 7, 4, 7, 7, 7, 7], // z = 9 (golden vault gate)
        [7, 7, 7, 7, 7, 7, 7, 7, 7], // z = 10
    ],
    spawn: (4, 1),
    spawn_yaw: 0,
    gate: (4, 9),
    lever_count: 2,
    levers: [(1, 6), (7, 6)],
    relic_count: 3,
    relics: [(4, 4), (1, 3), (7, 3)],
    torch_count: 4,
    torches: [(1, 1), (7, 1), (2, 8), (6, 8)],
    guardian_count: 2,
    guardians: [
        GuardianSpawn {
            gx: 4,
            gz: 5,
            span_x_q8: 256,
            span_z_q8: 0,
        },
        GuardianSpawn {
            gx: 4,
            gz: 8,
            span_x_q8: 512,
            span_z_q8: 0,
        },
    ],
    palette: ChamberPalette {
        sky_top: (0x16, 0x0C, 0x1E),
        fog: (0x26, 0x14, 0x1C),
        floor_a: (0x62, 0x56, 0x6E),
        floor_b: (0x4E, 0x44, 0x5A),
        wall: (0x3A, 0x32, 0x46),
        trim: (0xE8, 0xBA, 0x4A),
        pit: (0x9E, 0x2E, 0x14),
    },
};
