//! Zero-heap SNES 16-bit course maps, tiles, enemy/platform spawn descriptors, and world themes
//! for Super Badger (`#![no_std]`, `#![forbid(unsafe_code)]`).

use badger_compositor::Color;

/// Native SNES-inspired 16:9 retro surface width in pixels (`20` tiles of `16 px`).
pub const SURFACE_WIDTH: u32 = 320;
/// Native SNES-inspired 16:9 retro surface height in pixels.
pub const SURFACE_HEIGHT: u32 = 180;
/// Tile dimension in pixels (`16 × 16`).
pub const TILE_SIZE: i32 = 16;
/// Number of horizontal tiles per course (`140 × 16 = 2240 px`).
pub const LEVEL_COLS: usize = 140;
/// Number of vertical tiles per course (`12 × 16 = 192 px`).
pub const LEVEL_ROWS: usize = 12;
/// Total tile cells in one course.
pub const LEVEL_CELLS: usize = LEVEL_COLS * LEVEL_ROWS;

/// Maximum enemy spawn points per course.
pub const MAX_ENEMY_SPAWNS: usize = 32;
/// Maximum moving platforms per course.
pub const MAX_PLATFORMS: usize = 6;
/// Maximum animated block bumps tracked simultaneously.
pub const MAX_BUMPS: usize = 4;

/// Eight Super Mario World-inspired courses across the branching Badger Land Overworld Map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StageId {
    /// World 1-1: Sunlit Yoshi's Island-style grasslands, spotted hills, pipes, and Goal Gate.
    BadgerIsland,
    /// World 1-2A (Upper Route): Breezy emerald highlands with elevated bridges and coin arcs.
    SkywayHills,
    /// World 1-2B (Lower Route): Underground crystal cavern with blue brick ledges and Shellbacks.
    DonutCavern,
    /// World 1-3A (Upper Route): Golden sunset athletic sky-bridges, moving lifts, and high leaps.
    SkylineBridge,
    /// World 1-3B (Lower Route): Deep amethyst crystal chasm with moving lifts and Spinies.
    CrystalDepths,
    /// World 1-4 (Reconvergence): Sunset mountain pass where upper and lower routes merge!
    TwinPeakGate,
    /// World 1-5A (Bonus Ridge): Starry twilight athletic ridge packed with power-ups & coins.
    StarlightRidge,
    /// World 1-6 (Finale): Lava fortress with stone arches and King Spike on the axe bridge.
    BowserKeep,
}

impl StageId {
    /// Ordered list of all 8 courses matching [`crate::world_map::MAP_NODES`] indices.
    pub const ALL: [Self; 8] = [
        Self::BadgerIsland,
        Self::SkywayHills,
        Self::DonutCavern,
        Self::SkylineBridge,
        Self::CrystalDepths,
        Self::TwinPeakGate,
        Self::StarlightRidge,
        Self::BowserKeep,
    ];

    /// Zero-based index `0..8`.
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::BadgerIsland => 0,
            Self::SkywayHills => 1,
            Self::DonutCavern => 2,
            Self::SkylineBridge => 3,
            Self::CrystalDepths => 4,
            Self::TwinPeakGate => 5,
            Self::StarlightRidge => 6,
            Self::BowserKeep => 7,
        }
    }

    /// World code displayed on Overworld Map, HUD, and intro card (e.g. `"1-2A"`).
    #[must_use]
    pub const fn world_code(self) -> &'static str {
        match self {
            Self::BadgerIsland => "1-1",
            Self::SkywayHills => "1-2A",
            Self::DonutCavern => "1-2B",
            Self::SkylineBridge => "1-3A",
            Self::CrystalDepths => "1-3B",
            Self::TwinPeakGate => "1-4",
            Self::StarlightRidge => "1-5A",
            Self::BowserKeep => "1-6",
        }
    }

    /// Uppercase course title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::BadgerIsland => "BADGER ISLAND",
            Self::SkywayHills => "SKYWAY HILLS",
            Self::DonutCavern => "DONUT CAVERN",
            Self::SkylineBridge => "SKYLINE BRIDGE",
            Self::CrystalDepths => "CRYSTAL DEPTHS",
            Self::TwinPeakGate => "TWIN PEAK GATE",
            Self::StarlightRidge => "STARLIGHT RIDGE",
            Self::BowserKeep => "KING SPIKE KEEP",
        }
    }

    /// Returns `true` for the final boss fortress (`1-6 King Spike Keep`).
    #[must_use]
    pub const fn is_final_castle(self) -> bool {
        matches!(self, Self::BowserKeep)
    }

    /// Immutable SNES color palette for this course.
    #[must_use]
    pub const fn theme(self) -> StageTheme {
        match self {
            Self::BadgerIsland => StageTheme {
                sky_top: Color::rgb(0x48, 0x98, 0xF8),
                sky_bottom: Color::rgb(0xA8, 0xE0, 0xFF),
                hill_far: Color::rgb(0x38, 0xA8, 0x88),
                hill_far_spot: Color::rgb(0x60, 0xCC, 0xA8),
                hill_near: Color::rgb(0x28, 0x96, 0x48),
                hill_near_spot: Color::rgb(0x54, 0xC8, 0x6C),
                ground_top: Color::rgb(0x38, 0xC0, 0x40),
                ground_top_hi: Color::rgb(0x88, 0xF0, 0x68),
                ground_fill: Color::rgb(0xC8, 0x84, 0x44),
                ground_shade: Color::rgb(0x8C, 0x52, 0x24),
                brick_main: Color::rgb(0xD8, 0x70, 0x30),
                brick_hi: Color::rgb(0xF8, 0xB0, 0x68),
                brick_dark: Color::rgb(0x78, 0x34, 0x14),
                is_underground: false,
                is_castle: false,
            },
            Self::SkywayHills => StageTheme {
                sky_top: Color::rgb(0x28, 0xB0, 0xF8),
                sky_bottom: Color::rgb(0xCC, 0xF4, 0xFF),
                hill_far: Color::rgb(0x48, 0xC0, 0x78),
                hill_far_spot: Color::rgb(0x88, 0xE8, 0x9C),
                hill_near: Color::rgb(0x34, 0xA8, 0x54),
                hill_near_spot: Color::rgb(0x70, 0xDC, 0x7C),
                ground_top: Color::rgb(0x50, 0xD0, 0x58),
                ground_top_hi: Color::rgb(0xA4, 0xF8, 0x88),
                ground_fill: Color::rgb(0xD8, 0x9C, 0x58),
                ground_shade: Color::rgb(0x98, 0x64, 0x30),
                brick_main: Color::rgb(0xE0, 0x88, 0x3C),
                brick_hi: Color::rgb(0xFF, 0xC8, 0x7C),
                brick_dark: Color::rgb(0x84, 0x44, 0x18),
                is_underground: false,
                is_castle: false,
            },
            Self::DonutCavern => StageTheme {
                sky_top: Color::rgb(0x0E, 0x12, 0x2E),
                sky_bottom: Color::rgb(0x1E, 0x28, 0x58),
                hill_far: Color::rgb(0x1A, 0x2C, 0x5C),
                hill_far_spot: Color::rgb(0x40, 0x74, 0xB8),
                hill_near: Color::rgb(0x26, 0x3C, 0x74),
                hill_near_spot: Color::rgb(0x5C, 0xA8, 0xE8),
                ground_top: Color::rgb(0x48, 0x98, 0xD8),
                ground_top_hi: Color::rgb(0x94, 0xDC, 0xFF),
                ground_fill: Color::rgb(0x30, 0x4C, 0x88),
                ground_shade: Color::rgb(0x1C, 0x2C, 0x54),
                brick_main: Color::rgb(0x46, 0x6C, 0xB4),
                brick_hi: Color::rgb(0x84, 0xB0, 0xEC),
                brick_dark: Color::rgb(0x20, 0x34, 0x62),
                is_underground: true,
                is_castle: false,
            },
            Self::SkylineBridge => StageTheme {
                sky_top: Color::rgb(0x4C, 0x5C, 0xC8),
                sky_bottom: Color::rgb(0xFF, 0xB0, 0x68),
                hill_far: Color::rgb(0x90, 0x60, 0xB8),
                hill_far_spot: Color::rgb(0xC8, 0x88, 0xD8),
                hill_near: Color::rgb(0xD4, 0x74, 0x58),
                hill_near_spot: Color::rgb(0xF8, 0xA8, 0x78),
                ground_top: Color::rgb(0xE8, 0x9C, 0x38),
                ground_top_hi: Color::rgb(0xFF, 0xDC, 0x78),
                ground_fill: Color::rgb(0xB8, 0x5C, 0x34),
                ground_shade: Color::rgb(0x74, 0x34, 0x1C),
                brick_main: Color::rgb(0xDC, 0x88, 0x38),
                brick_hi: Color::rgb(0xFF, 0xCC, 0x74),
                brick_dark: Color::rgb(0x7C, 0x40, 0x18),
                is_underground: false,
                is_castle: false,
            },
            Self::CrystalDepths => StageTheme {
                sky_top: Color::rgb(0x16, 0x0C, 0x2C),
                sky_bottom: Color::rgb(0x32, 0x18, 0x58),
                hill_far: Color::rgb(0x3C, 0x20, 0x68),
                hill_far_spot: Color::rgb(0x90, 0x54, 0xD8),
                hill_near: Color::rgb(0x52, 0x2C, 0x84),
                hill_near_spot: Color::rgb(0xC4, 0x78, 0xFF),
                ground_top: Color::rgb(0x98, 0x54, 0xE0),
                ground_top_hi: Color::rgb(0xDC, 0xA4, 0xFF),
                ground_fill: Color::rgb(0x4A, 0x28, 0x74),
                ground_shade: Color::rgb(0x28, 0x14, 0x46),
                brick_main: Color::rgb(0x6E, 0x3C, 0xA4),
                brick_hi: Color::rgb(0xB0, 0x78, 0xEC),
                brick_dark: Color::rgb(0x34, 0x1A, 0x58),
                is_underground: true,
                is_castle: false,
            },
            Self::TwinPeakGate => StageTheme {
                sky_top: Color::rgb(0x2E, 0x58, 0xB8),
                sky_bottom: Color::rgb(0xF8, 0xC8, 0x78),
                hill_far: Color::rgb(0x54, 0x70, 0x98),
                hill_far_spot: Color::rgb(0x8C, 0xA8, 0xCC),
                hill_near: Color::rgb(0x74, 0x5C, 0x4C),
                hill_near_spot: Color::rgb(0xB8, 0x94, 0x70),
                ground_top: Color::rgb(0x58, 0xA8, 0x48),
                ground_top_hi: Color::rgb(0xA0, 0xE4, 0x74),
                ground_fill: Color::rgb(0x94, 0x6C, 0x48),
                ground_shade: Color::rgb(0x5C, 0x40, 0x28),
                brick_main: Color::rgb(0xB4, 0x78, 0x44),
                brick_hi: Color::rgb(0xE8, 0xB4, 0x78),
                brick_dark: Color::rgb(0x64, 0x3C, 0x1C),
                is_underground: false,
                is_castle: false,
            },
            Self::StarlightRidge => StageTheme {
                sky_top: Color::rgb(0x10, 0x1C, 0x4C),
                sky_bottom: Color::rgb(0x2E, 0x44, 0x98),
                hill_far: Color::rgb(0x24, 0x38, 0x78),
                hill_far_spot: Color::rgb(0x58, 0x84, 0xD8),
                hill_near: Color::rgb(0x2E, 0x4C, 0x88),
                hill_near_spot: Color::rgb(0x78, 0xB4, 0xFF),
                ground_top: Color::rgb(0x48, 0xB8, 0xC8),
                ground_top_hi: Color::rgb(0x98, 0xF4, 0xFF),
                ground_fill: Color::rgb(0x34, 0x50, 0x88),
                ground_shade: Color::rgb(0x1E, 0x2E, 0x58),
                brick_main: Color::rgb(0x54, 0x74, 0xB8),
                brick_hi: Color::rgb(0x98, 0xC0, 0xF8),
                brick_dark: Color::rgb(0x24, 0x38, 0x68),
                is_underground: false,
                is_castle: false,
            },
            Self::BowserKeep => StageTheme {
                sky_top: Color::rgb(0x16, 0x0C, 0x18),
                sky_bottom: Color::rgb(0x4C, 0x16, 0x14),
                hill_far: Color::rgb(0x28, 0x1C, 0x2C),
                hill_far_spot: Color::rgb(0x48, 0x2C, 0x38),
                hill_near: Color::rgb(0x38, 0x2A, 0x36),
                hill_near_spot: Color::rgb(0x7C, 0x38, 0x24),
                ground_top: Color::rgb(0x7A, 0x7E, 0x8C),
                ground_top_hi: Color::rgb(0xB4, 0xBA, 0xC8),
                ground_fill: Color::rgb(0x4C, 0x4E, 0x5C),
                ground_shade: Color::rgb(0x2A, 0x2C, 0x36),
                brick_main: Color::rgb(0x64, 0x66, 0x74),
                brick_hi: Color::rgb(0x9C, 0xA0, 0xB0),
                brick_dark: Color::rgb(0x30, 0x32, 0x3C),
                is_underground: false,
                is_castle: true,
            },
        }
    }
}

/// Immutable SNES color palette for one [`StageId`].
#[derive(Clone, Copy, Debug)]
pub struct StageTheme {
    pub sky_top: Color,
    pub sky_bottom: Color,
    pub hill_far: Color,
    pub hill_far_spot: Color,
    pub hill_near: Color,
    pub hill_near_spot: Color,
    pub ground_top: Color,
    pub ground_top_hi: Color,
    pub ground_fill: Color,
    pub ground_shade: Color,
    pub brick_main: Color,
    pub brick_hi: Color,
    pub brick_dark: Color,
    pub is_underground: bool,
    pub is_castle: bool,
}

/// Tile types populating the `140 × 12` course grid.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Empty = 0,
    GroundTop = 1,
    GroundFill = 2,
    Brick = 3,
    QuestionCoin = 4,
    QuestionPower = 5,
    QuestionStar = 6,
    QuestionOneUp = 7,
    UsedBlock = 8,
    HardBlock = 9,
    PipeTopL = 10,
    PipeTopR = 11,
    PipeBodyL = 12,
    PipeBodyR = 13,
    Coin = 14,
    Bridge = 15,
    LavaTop = 16,
    LavaFill = 17,
    GoalPost = 18,
    GoalGateTop = 19,
    Axe = 20,
    Checkpoint = 21,
}

impl Tile {
    /// Returns `true` when this tile blocks movement from all four sides.
    #[must_use]
    pub const fn is_solid(self) -> bool {
        matches!(
            self,
            Self::GroundTop
                | Self::GroundFill
                | Self::Brick
                | Self::QuestionCoin
                | Self::QuestionPower
                | Self::QuestionStar
                | Self::QuestionOneUp
                | Self::UsedBlock
                | Self::HardBlock
                | Self::PipeTopL
                | Self::PipeTopR
                | Self::PipeBodyL
                | Self::PipeBodyR
        )
    }

    /// Returns `true` when this tile supports standing on top (solid or one-way bridge).
    #[must_use]
    pub const fn is_one_way_top(self) -> bool {
        matches!(self, Self::Bridge)
    }

    /// Returns `true` when this tile is an interactive `?` block.
    #[must_use]
    pub const fn is_question(self) -> bool {
        matches!(
            self,
            Self::QuestionCoin | Self::QuestionPower | Self::QuestionStar | Self::QuestionOneUp
        )
    }

    /// Returns `true` when touching this tile harms the player (lava).
    #[must_use]
    pub const fn is_hazard(self) -> bool {
        matches!(self, Self::LavaTop | Self::LavaFill)
    }
}

/// Enemy species spawned from course metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnemySpawnKind {
    Goomba,
    GreenKoopa,
    RedKoopa,
    Piranha,
    Spiny,
    BossSpike,
}

/// Immutable enemy spawn point inside a course.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EnemySpawn {
    pub col: u8,
    pub row: u8,
    pub kind: EnemySpawnKind,
}

impl EnemySpawn {
    #[must_use]
    pub const fn new(col: u8, row: u8, kind: EnemySpawnKind) -> Self {
        Self { col, row, kind }
    }
}

/// Moving platform descriptor (axis-aligned oscillating lift).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlatformSpawn {
    pub x_px: i16,
    pub y_px: i16,
    pub width_px: u8,
    pub range_x: i16,
    pub range_y: i16,
    pub period_ticks: u16,
}

impl PlatformSpawn {
    #[must_use]
    pub const fn new(
        x_px: i16,
        y_px: i16,
        width_px: u8,
        range_x: i16,
        range_y: i16,
        period_ticks: u16,
    ) -> Self {
        Self {
            x_px,
            y_px,
            width_px,
            range_x,
            range_y,
            period_ticks,
        }
    }
}

/// Active block-bump bounce animation when hit from below.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockBump {
    pub col: u8,
    pub row: u8,
    pub timer: u8,
}

/// Mutable course grid and spawn descriptors (`#![no_std]`, zero-heap).
#[derive(Clone)]
pub struct StageMap {
    stage: StageId,
    tiles: [Tile; LEVEL_CELLS],
    enemy_spawns: [Option<EnemySpawn>; MAX_ENEMY_SPAWNS],
    enemy_count: usize,
    platforms: [Option<PlatformSpawn>; MAX_PLATFORMS],
    platform_count: usize,
    goal_col: u8,
    checkpoint_col: u8,
    bumps: [BlockBump; MAX_BUMPS],
}

impl StageMap {
    /// Generates the complete playable course for `stage`.
    #[must_use]
    pub fn generate(stage: StageId) -> Self {
        let mut map = Self {
            stage,
            tiles: [Tile::Empty; LEVEL_CELLS],
            enemy_spawns: [None; MAX_ENEMY_SPAWNS],
            enemy_count: 0,
            platforms: [None; MAX_PLATFORMS],
            platform_count: 0,
            goal_col: 130,
            checkpoint_col: 66,
            bumps: [BlockBump::default(); MAX_BUMPS],
        };
        match stage {
            StageId::BadgerIsland => map.build_badger_island(),
            StageId::SkywayHills => map.build_skyway_hills(),
            StageId::DonutCavern => map.build_donut_cavern(),
            StageId::SkylineBridge => map.build_skyline_bridge(),
            StageId::CrystalDepths => map.build_crystal_depths(),
            StageId::TwinPeakGate => map.build_twin_peak_gate(),
            StageId::StarlightRidge => map.build_starlight_ridge(),
            StageId::BowserKeep => map.build_bowser_keep(),
        }
        map
    }

    #[must_use]
    pub const fn stage(&self) -> StageId {
        self.stage
    }

    #[must_use]
    pub const fn goal_col(&self) -> u8 {
        self.goal_col
    }

    #[must_use]
    pub const fn checkpoint_col(&self) -> u8 {
        self.checkpoint_col
    }

    #[must_use]
    pub fn tile(&self, col: i32, row: i32) -> Tile {
        if col < 0 || col >= LEVEL_COLS as i32 {
            return Tile::HardBlock;
        }
        if row < 0 {
            return Tile::Empty;
        }
        if row >= LEVEL_ROWS as i32 {
            return Tile::Empty;
        }
        self.tiles[(row as usize) * LEVEL_COLS + (col as usize)]
    }

    pub fn set_tile(&mut self, col: usize, row: usize, tile: Tile) {
        if col < LEVEL_COLS && row < LEVEL_ROWS {
            self.tiles[row * LEVEL_COLS + col] = tile;
        }
    }

    /// Triggers a short upward bump animation on `(col, row)`.
    pub fn trigger_bump(&mut self, col: usize, row: usize) {
        for slot in &mut self.bumps {
            if slot.timer == 0 {
                *slot = BlockBump {
                    col: col as u8,
                    row: row as u8,
                    timer: 8,
                };
                return;
            }
        }
        self.bumps[0] = BlockBump {
            col: col as u8,
            row: row as u8,
            timer: 8,
        };
    }

    /// Advances all active block bump timers by one tick.
    pub fn tick_bumps(&mut self) {
        for slot in &mut self.bumps {
            if slot.timer > 0 {
                slot.timer -= 1;
            }
        }
    }

    /// Returns vertical pixel offset (`0..=4`) for a bumped block at `(col, row)`.
    #[must_use]
    pub fn bump_offset_px(&self, col: usize, row: usize) -> i32 {
        for slot in &self.bumps {
            if slot.timer > 0 && usize::from(slot.col) == col && usize::from(slot.row) == row {
                let t = i32::from(slot.timer);
                return if t > 4 { 8 - t } else { t };
            }
        }
        0
    }

    #[must_use]
    pub fn enemy_spawns(&self) -> &[Option<EnemySpawn>] {
        &self.enemy_spawns[..self.enemy_count]
    }

    #[must_use]
    pub fn platform_spawns(&self) -> &[Option<PlatformSpawn>] {
        &self.platforms[..self.platform_count]
    }

    fn add_enemy(&mut self, col: u8, row: u8, kind: EnemySpawnKind) {
        if self.enemy_count < MAX_ENEMY_SPAWNS {
            self.enemy_spawns[self.enemy_count] = Some(EnemySpawn::new(col, row, kind));
            self.enemy_count += 1;
        }
    }

    fn add_platform(&mut self, spawn: PlatformSpawn) {
        if self.platform_count < MAX_PLATFORMS {
            self.platforms[self.platform_count] = Some(spawn);
            self.platform_count += 1;
        }
    }

    fn fill_ground(&mut self, col_start: usize, col_end: usize, top_row: usize) {
        for col in col_start..col_end.min(LEVEL_COLS) {
            self.set_tile(col, top_row, Tile::GroundTop);
            for row in (top_row + 1)..LEVEL_ROWS {
                self.set_tile(col, row, Tile::GroundFill);
            }
        }
    }

    fn fill_lava(&mut self, col_start: usize, col_end: usize, top_row: usize) {
        for col in col_start..col_end.min(LEVEL_COLS) {
            self.set_tile(col, top_row, Tile::LavaTop);
            for row in (top_row + 1)..LEVEL_ROWS {
                self.set_tile(col, row, Tile::LavaFill);
            }
        }
    }

    fn place_pipe(&mut self, col: usize, top_row: usize, bottom_row: usize) {
        self.set_tile(col, top_row, Tile::PipeTopL);
        self.set_tile(col + 1, top_row, Tile::PipeTopR);
        for row in (top_row + 1)..=bottom_row.min(LEVEL_ROWS - 1) {
            self.set_tile(col, row, Tile::PipeBodyL);
            self.set_tile(col + 1, row, Tile::PipeBodyR);
        }
    }

    fn place_stairs_up(&mut self, start_col: usize, height: usize, base_row: usize) {
        for step in 0..height {
            let col = start_col + step;
            for h in 0..=step {
                self.set_tile(col, base_row - h, Tile::HardBlock);
            }
        }
    }

    fn place_stairs_down(&mut self, start_col: usize, height: usize, base_row: usize) {
        for step in 0..height {
            let col = start_col + step;
            let h_max = height - 1 - step;
            for h in 0..=h_max {
                self.set_tile(col, base_row - h, Tile::HardBlock);
            }
        }
    }

    fn place_goal_gate(&mut self, col: usize, ground_row: usize) {
        self.goal_col = col as u8;
        let top_row = ground_row.saturating_sub(6);
        self.set_tile(col, top_row, Tile::GoalGateTop);
        for row in (top_row + 1)..ground_row {
            self.set_tile(col, row, Tile::GoalPost);
        }
    }

    fn place_coins(&mut self, col_start: usize, count: usize, row: usize) {
        for i in 0..count {
            self.set_tile(col_start + i, row, Tile::Coin);
        }
    }

    // -----------------------------------------------------------------------
    // World 1-1: Badger Island (classic Super Mario World opening stage)
    // -----------------------------------------------------------------------
    fn build_badger_island(&mut self) {
        // Main grassy ground segments with classic pit gaps.
        self.fill_ground(0, 44, 10);
        self.fill_ground(47, 78, 10);
        self.fill_ground(82, 104, 10);
        self.fill_ground(107, LEVEL_COLS, 10);

        // Opening question-block & brick cluster (instant iconic Mario 1-1 feel!).
        self.set_tile(10, 7, Tile::QuestionCoin);
        self.set_tile(14, 7, Tile::Brick);
        self.set_tile(15, 7, Tile::QuestionPower);
        self.set_tile(16, 7, Tile::Brick);
        self.set_tile(17, 7, Tile::QuestionCoin);
        self.set_tile(18, 7, Tile::Brick);
        self.set_tile(16, 4, Tile::QuestionCoin);
        self.place_coins(14, 5, 5);

        // First green warp pipes + Piranha Plant.
        self.place_pipe(23, 8, 9);
        self.place_pipe(31, 7, 9);
        self.add_enemy(31, 7, EnemySpawnKind::Piranha);
        self.place_pipe(39, 7, 9);

        // Coin arc over first pit (cols 44..47).
        self.set_tile(44, 7, Tile::Coin);
        self.set_tile(45, 6, Tile::Coin);
        self.set_tile(46, 7, Tile::Coin);

        // Elevated bridge & bonus Star block.
        for col in 50..57 {
            self.set_tile(col, 7, Tile::Bridge);
        }
        self.place_coins(51, 5, 6);
        self.set_tile(59, 6, Tile::Brick);
        self.set_tile(60, 6, Tile::QuestionStar);
        self.set_tile(61, 6, Tile::Brick);

        // Midway checkpoint gate.
        self.checkpoint_col = 66;
        self.set_tile(66, 9, Tile::Checkpoint);
        self.set_tile(66, 8, Tile::Checkpoint);

        // Brick & power-up row after checkpoint.
        self.set_tile(71, 7, Tile::Brick);
        self.set_tile(72, 7, Tile::QuestionPower);
        self.set_tile(73, 7, Tile::Brick);
        self.set_tile(75, 4, Tile::QuestionOneUp);

        // Wide pit (78..82) crossed via wooden bridge or jump.
        self.set_tile(79, 8, Tile::Bridge);
        self.set_tile(80, 8, Tile::Bridge);
        self.place_coins(78, 4, 6);

        // Pipe garden + staircase to high bonus path.
        self.place_pipe(86, 8, 9);
        self.add_enemy(86, 8, EnemySpawnKind::Piranha);
        self.place_stairs_up(92, 4, 9);
        self.place_stairs_down(97, 4, 9);
        self.place_coins(94, 4, 4);

        // Final sprint stairs & Super Mario World Goal Gate!
        self.set_tile(110, 7, Tile::Brick);
        self.set_tile(111, 7, Tile::QuestionCoin);
        self.set_tile(112, 7, Tile::Brick);
        self.place_stairs_up(117, 5, 9);
        self.place_goal_gate(129, 10);

        // Classic enemy pacing across the island.
        self.add_enemy(16, 9, EnemySpawnKind::Goomba);
        self.add_enemy(21, 9, EnemySpawnKind::Goomba);
        self.add_enemy(28, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(36, 9, EnemySpawnKind::Goomba);
        self.add_enemy(52, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(55, 6, EnemySpawnKind::Goomba);
        self.add_enemy(62, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(74, 9, EnemySpawnKind::Goomba);
        self.add_enemy(76, 9, EnemySpawnKind::Goomba);
        self.add_enemy(90, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(102, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(111, 9, EnemySpawnKind::Goomba);
        self.add_enemy(114, 9, EnemySpawnKind::GreenKoopa);
    }

    // -----------------------------------------------------------------------
    // World 1-2: Donut Cavern (underground crystal cave)
    // -----------------------------------------------------------------------
    fn build_donut_cavern(&mut self) {
        // Cavern ceiling (classic underground SMB/SMW roof!).
        for col in 0..124 {
            self.set_tile(col, 0, Tile::GroundFill);
            if !(36..48).contains(&col) && !(84..94).contains(&col) {
                self.set_tile(col, 1, Tile::Brick);
            }
        }

        // Cavern floor segments.
        self.fill_ground(0, 32, 10);
        self.fill_ground(36, 62, 10);
        self.fill_ground(66, 92, 10);
        self.fill_ground(96, LEVEL_COLS, 10);

        // Starting power-up & coin tunnel.
        self.set_tile(9, 7, Tile::QuestionPower);
        self.set_tile(10, 7, Tile::QuestionCoin);
        self.set_tile(11, 7, Tile::QuestionCoin);
        self.set_tile(12, 7, Tile::QuestionCoin);

        // Blue stone pillars & coin alcoves.
        self.fill_ground(17, 21, 8);
        self.place_coins(17, 4, 6);
        self.fill_ground(24, 28, 7);
        self.set_tile(26, 4, Tile::QuestionCoin);

        // Moving horizontal lift over first cavern chasm (32..36).
        self.add_platform(PlatformSpawn::new(33 * 16, 9 * 16, 40, 20, 0, 100));
        self.place_coins(32, 4, 6);

        // Underground brick chambers & pipes.
        for col in 40..49 {
            self.set_tile(col, 6, Tile::Brick);
        }
        self.place_coins(41, 7, 5);
        self.set_tile(44, 3, Tile::QuestionStar);

        self.place_pipe(53, 8, 9);
        self.add_enemy(53, 8, EnemySpawnKind::Piranha);
        self.place_pipe(58, 7, 9);

        // Vertical lift over second chasm (62..66).
        self.add_platform(PlatformSpawn::new(63 * 16, 8 * 16, 40, 0, 24, 96));

        // Checkpoint!
        self.checkpoint_col = 68;
        self.set_tile(68, 9, Tile::Checkpoint);
        self.set_tile(68, 8, Tile::Checkpoint);

        // Crystal ledge climb + 1-UP.
        self.set_tile(73, 7, Tile::Brick);
        self.set_tile(74, 7, Tile::QuestionPower);
        self.set_tile(75, 7, Tile::Brick);
        for col in 78..85 {
            self.set_tile(col, 7, Tile::Bridge);
        }
        self.place_coins(79, 5, 5);
        self.set_tile(88, 5, Tile::QuestionOneUp);

        // Third chasm (92..96) with horizontal lift.
        self.add_platform(PlatformSpawn::new(93 * 16, 8 * 16, 40, 22, 0, 90));

        // Exit stairs & Goal Gate outside the cavern mouth!
        self.place_pipe(103, 8, 9);
        self.add_enemy(103, 8, EnemySpawnKind::Piranha);
        self.place_stairs_up(112, 5, 9);
        self.place_goal_gate(129, 10);

        // Cavern enemies (including Spinies for SMW Spin Jump!).
        self.add_enemy(14, 9, EnemySpawnKind::Goomba);
        self.add_enemy(22, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(29, 9, EnemySpawnKind::Spiny);
        self.add_enemy(42, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(47, 9, EnemySpawnKind::Goomba);
        self.add_enemy(50, 9, EnemySpawnKind::Spiny);
        self.add_enemy(74, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(81, 6, EnemySpawnKind::Goomba);
        self.add_enemy(87, 9, EnemySpawnKind::Spiny);
        self.add_enemy(100, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(108, 9, EnemySpawnKind::RedKoopa);
    }

    // -----------------------------------------------------------------------
    // World 1-3: Skyline Bridge (sunset athletic stage with moving lifts)
    // -----------------------------------------------------------------------
    fn build_skyline_bridge(&mut self) {
        // Starting terrace & ending terrace, mostly aerial bridges in between!
        self.fill_ground(0, 14, 10);
        self.fill_ground(64, 74, 10);
        self.fill_ground(118, LEVEL_COLS, 10);

        self.set_tile(8, 7, Tile::QuestionPower);
        self.set_tile(9, 7, Tile::QuestionCoin);

        // Elevated sunset bridges.
        for col in 16..25 {
            self.set_tile(col, 9, Tile::Bridge);
        }
        self.place_coins(18, 5, 7);

        for col in 27..35 {
            self.set_tile(col, 7, Tile::Bridge);
        }
        self.set_tile(30, 4, Tile::QuestionCoin);
        self.set_tile(31, 4, Tile::QuestionPower);

        // Moving horizontal lift (cols 36..43).
        self.add_platform(PlatformSpawn::new(39 * 16, 8 * 16, 44, 34, 0, 110));
        self.place_coins(37, 5, 5);

        // High & low split bridges.
        for col in 44..54 {
            self.set_tile(col, 9, Tile::Bridge);
        }
        for col in 46..53 {
            self.set_tile(col, 5, Tile::Bridge);
        }
        self.place_coins(47, 5, 3);
        self.set_tile(49, 2, Tile::QuestionStar);

        // Vertical lift up to checkpoint island.
        self.add_platform(PlatformSpawn::new(56 * 16, 8 * 16, 44, 0, 28, 100));
        self.add_platform(PlatformSpawn::new(60 * 16, 7 * 16, 40, 0, -24, 96));

        // Midway checkpoint island.
        self.checkpoint_col = 67;
        self.set_tile(67, 9, Tile::Checkpoint);
        self.set_tile(67, 8, Tile::Checkpoint);
        self.set_tile(71, 7, Tile::QuestionPower);

        // Second athletic gauntlet: staggered sky bridges + lifts.
        for col in 76..84 {
            self.set_tile(col, 8, Tile::Bridge);
        }
        self.place_coins(77, 6, 6);

        self.add_platform(PlatformSpawn::new(87 * 16, 7 * 16, 44, 30, 0, 100));

        for col in 92..102 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.set_tile(96, 3, Tile::QuestionOneUp);
        self.place_coins(94, 5, 4);

        for col in 104..111 {
            self.set_tile(col, 8, Tile::Bridge);
        }
        self.add_platform(PlatformSpawn::new(113 * 16, 8 * 16, 44, 24, 0, 96));

        // Final goal terrace.
        self.place_stairs_up(121, 4, 9);
        self.place_goal_gate(130, 10);

        // Sky bridge enemies.
        self.add_enemy(20, 8, EnemySpawnKind::RedKoopa);
        self.add_enemy(31, 6, EnemySpawnKind::RedKoopa);
        self.add_enemy(47, 8, EnemySpawnKind::Goomba);
        self.add_enemy(50, 4, EnemySpawnKind::RedKoopa);
        self.add_enemy(70, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(80, 7, EnemySpawnKind::RedKoopa);
        self.add_enemy(95, 5, EnemySpawnKind::Spiny);
        self.add_enemy(99, 5, EnemySpawnKind::RedKoopa);
        self.add_enemy(107, 7, EnemySpawnKind::GreenKoopa);
        self.add_enemy(120, 9, EnemySpawnKind::Goomba);
    }

    // -----------------------------------------------------------------------
    // World 1-4: King Spike's Keep (SNES lava fortress + boss bridge + axe)
    // -----------------------------------------------------------------------
    fn build_bowser_keep(&mut self) {
        // Castle roof.
        for col in 0..LEVEL_COLS {
            self.set_tile(col, 0, Tile::GroundFill);
        }
        // Continuous glowing lava moat underneath gaps.
        self.fill_lava(0, LEVEL_COLS, 11);

        // Fortress stone floor islands.
        self.fill_ground(0, 22, 10);
        self.fill_ground(26, 46, 10);
        self.fill_ground(50, 74, 10);
        self.fill_ground(78, 102, 10);
        // Boss arena bridge (cols 106..126) over glowing lava!
        for col in 106..126 {
            self.set_tile(col, 9, Tile::Bridge);
        }
        // Victory dais beyond the axe.
        self.fill_ground(126, LEVEL_COLS, 10);

        // Fire Flower right at the castle entrance!
        self.set_tile(7, 7, Tile::QuestionPower);
        self.set_tile(8, 7, Tile::QuestionPower);
        self.set_tile(14, 7, Tile::Brick);
        self.set_tile(15, 7, Tile::QuestionCoin);
        self.set_tile(16, 7, Tile::Brick);

        // Lava moat 1 (22..26) with bridge stepping stone.
        self.set_tile(23, 9, Tile::HardBlock);
        self.set_tile(24, 9, Tile::HardBlock);
        self.place_coins(22, 4, 7);

        // Fortress battlements & Spinies.
        self.fill_ground(31, 35, 8);
        self.set_tile(33, 5, Tile::QuestionCoin);
        self.fill_ground(39, 43, 8);

        // Lava moat 2 (46..50) with moving lift.
        self.add_platform(PlatformSpawn::new(47 * 16, 8 * 16, 40, 20, 0, 90));

        // Castle checkpoint!
        self.checkpoint_col = 54;
        self.set_tile(54, 9, Tile::Checkpoint);
        self.set_tile(54, 8, Tile::Checkpoint);
        self.set_tile(58, 7, Tile::QuestionPower);
        self.set_tile(59, 7, Tile::QuestionPower);

        // High stone walkway over hazards.
        for col in 62..71 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.place_coins(63, 7, 4);

        // Lava moat 3 (74..78) with vertical lift.
        self.add_platform(PlatformSpawn::new(75 * 16, 8 * 16, 40, 0, 22, 90));

        // Pre-boss gauntlet & Star/Power blocks.
        self.set_tile(84, 7, Tile::HardBlock);
        self.set_tile(85, 7, Tile::QuestionPower);
        self.set_tile(86, 7, Tile::HardBlock);
        self.set_tile(93, 7, Tile::Brick);
        self.set_tile(94, 7, Tile::QuestionCoin);
        self.set_tile(95, 7, Tile::Brick);

        // Lava moat 4 (102..106) stepping stones into Boss Bridge.
        self.set_tile(103, 9, Tile::HardBlock);
        self.set_tile(104, 9, Tile::HardBlock);

        // Iconic glowing AXE at the end of the boss bridge!
        self.goal_col = 126;
        self.set_tile(126, 8, Tile::Axe);

        // Castle defenders + Boss King Spike on the bridge!
        self.add_enemy(17, 9, EnemySpawnKind::Spiny);
        self.add_enemy(29, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(37, 9, EnemySpawnKind::Spiny);
        self.add_enemy(44, 9, EnemySpawnKind::Goomba);
        self.add_enemy(64, 9, EnemySpawnKind::Spiny);
        self.add_enemy(68, 5, EnemySpawnKind::RedKoopa);
        self.add_enemy(82, 9, EnemySpawnKind::Spiny);
        self.add_enemy(90, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(98, 9, EnemySpawnKind::Spiny);
        self.add_enemy(118, 7, EnemySpawnKind::BossSpike);
    }

    // -----------------------------------------------------------------------
    // World 1-2A: Skyway Hills (Upper Route - breezy highlands & coin terraces)
    // -----------------------------------------------------------------------
    fn build_skyway_hills(&mut self) {
        self.fill_ground(0, 26, 10);
        self.fill_ground(29, 54, 9);
        self.fill_ground(58, 86, 10);
        self.fill_ground(90, 112, 9);
        self.fill_ground(115, LEVEL_COLS, 10);

        self.set_tile(9, 7, Tile::QuestionPower);
        self.set_tile(10, 7, Tile::Brick);
        self.set_tile(11, 7, Tile::QuestionCoin);
        self.place_coins(14, 5, 6);

        // Elevated highland bridges & pipes.
        self.place_pipe(20, 8, 9);
        self.add_enemy(20, 8, EnemySpawnKind::Piranha);
        for col in 34..43 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.place_coins(35, 7, 4);
        self.set_tile(46, 5, Tile::QuestionStar);

        // Moving horizontal lift over highland valley (54..58).
        self.add_platform(PlatformSpawn::new(55 * 16, 8 * 16, 40, 20, 0, 96));

        // Checkpoint!
        self.checkpoint_col = 64;
        self.set_tile(64, 9, Tile::Checkpoint);
        self.set_tile(64, 8, Tile::Checkpoint);
        self.set_tile(70, 7, Tile::QuestionPower);
        self.place_pipe(76, 7, 9);
        self.add_enemy(76, 7, EnemySpawnKind::Piranha);

        // Second valley lift + 1-UP cloud ledge.
        self.add_platform(PlatformSpawn::new(87 * 16, 8 * 16, 44, 0, 24, 92));
        for col in 95..103 {
            self.set_tile(col, 5, Tile::Bridge);
        }
        self.set_tile(99, 2, Tile::QuestionOneUp);
        self.place_coins(96, 6, 4);

        self.place_stairs_up(119, 4, 9);
        self.place_goal_gate(130, 10);

        self.add_enemy(16, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(33, 8, EnemySpawnKind::Goomba);
        self.add_enemy(38, 5, EnemySpawnKind::RedKoopa);
        self.add_enemy(48, 8, EnemySpawnKind::GreenKoopa);
        self.add_enemy(68, 9, EnemySpawnKind::Goomba);
        self.add_enemy(72, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(96, 8, EnemySpawnKind::GreenKoopa);
        self.add_enemy(106, 8, EnemySpawnKind::RedKoopa);
        self.add_enemy(117, 9, EnemySpawnKind::Goomba);
    }

    // -----------------------------------------------------------------------
    // World 1-3B: Crystal Depths (Lower Route - deep amethyst cavern & lifts)
    // -----------------------------------------------------------------------
    fn build_crystal_depths(&mut self) {
        for col in 0..124 {
            self.set_tile(col, 0, Tile::GroundFill);
        }
        self.fill_ground(0, 20, 10);
        self.fill_ground(24, 46, 10);
        self.fill_ground(50, 74, 10);
        self.fill_ground(80, 104, 10);
        self.fill_ground(110, LEVEL_COLS, 10);

        self.set_tile(8, 7, Tile::QuestionPower);
        self.set_tile(9, 7, Tile::QuestionCoin);
        self.add_platform(PlatformSpawn::new(21 * 16, 8 * 16, 40, 22, 0, 90));

        for col in 30..40 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.place_coins(31, 8, 5);
        self.set_tile(35, 3, Tile::QuestionStar);

        self.add_platform(PlatformSpawn::new(47 * 16, 8 * 16, 40, 0, 24, 88));

        self.checkpoint_col = 54;
        self.set_tile(54, 9, Tile::Checkpoint);
        self.set_tile(54, 8, Tile::Checkpoint);
        self.set_tile(60, 7, Tile::QuestionPower);
        self.place_pipe(66, 7, 9);
        self.add_enemy(66, 7, EnemySpawnKind::Piranha);

        self.add_platform(PlatformSpawn::new(76 * 16, 8 * 16, 44, 24, 0, 94));
        self.set_tile(88, 6, Tile::Brick);
        self.set_tile(89, 6, Tile::QuestionOneUp);
        self.set_tile(90, 6, Tile::Brick);
        self.place_coins(94, 6, 7);

        self.add_platform(PlatformSpawn::new(106 * 16, 8 * 16, 44, 24, 0, 90));
        self.place_stairs_up(116, 5, 9);
        self.place_goal_gate(129, 10);

        self.add_enemy(14, 9, EnemySpawnKind::Spiny);
        self.add_enemy(28, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(35, 5, EnemySpawnKind::Goomba);
        self.add_enemy(42, 9, EnemySpawnKind::Spiny);
        self.add_enemy(60, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(70, 9, EnemySpawnKind::Spiny);
        self.add_enemy(86, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(98, 9, EnemySpawnKind::Spiny);
        self.add_enemy(113, 9, EnemySpawnKind::GreenKoopa);
    }

    // -----------------------------------------------------------------------
    // World 1-4: Twin Peak Gate (Reconvergence mountain pass!)
    // -----------------------------------------------------------------------
    fn build_twin_peak_gate(&mut self) {
        self.fill_ground(0, 28, 10);
        self.fill_ground(32, 58, 9);
        self.fill_ground(62, 92, 10);
        self.fill_ground(96, LEVEL_COLS, 10);

        // Twin mountain step-peaks!
        self.place_stairs_up(12, 4, 9);
        self.place_stairs_down(17, 4, 9);
        self.set_tile(15, 3, Tile::QuestionPower);
        self.place_coins(13, 6, 4);

        self.add_platform(PlatformSpawn::new(29 * 16, 8 * 16, 40, 20, 0, 96));

        self.place_pipe(38, 7, 8);
        self.add_enemy(38, 7, EnemySpawnKind::Piranha);
        for col in 43..52 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.set_tile(47, 3, Tile::QuestionStar);
        self.place_coins(44, 7, 5);

        self.add_platform(PlatformSpawn::new(59 * 16, 8 * 16, 40, 0, 24, 90));

        self.checkpoint_col = 65;
        self.set_tile(65, 9, Tile::Checkpoint);
        self.set_tile(65, 8, Tile::Checkpoint);
        self.set_tile(70, 7, Tile::QuestionPower);

        // Second twin peak staircase before the castle valley!
        self.place_stairs_up(76, 5, 9);
        self.place_stairs_down(82, 5, 9);
        self.set_tile(80, 2, Tile::QuestionOneUp);

        self.add_platform(PlatformSpawn::new(93 * 16, 8 * 16, 40, 20, 0, 88));
        self.place_pipe(104, 7, 9);
        self.add_enemy(104, 7, EnemySpawnKind::Piranha);
        self.place_stairs_up(116, 5, 9);
        self.place_goal_gate(129, 10);

        self.add_enemy(23, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(35, 8, EnemySpawnKind::Goomba);
        self.add_enemy(46, 8, EnemySpawnKind::Spiny);
        self.add_enemy(54, 8, EnemySpawnKind::GreenKoopa);
        self.add_enemy(72, 9, EnemySpawnKind::RedKoopa);
        self.add_enemy(88, 9, EnemySpawnKind::Spiny);
        self.add_enemy(100, 9, EnemySpawnKind::GreenKoopa);
        self.add_enemy(111, 9, EnemySpawnKind::RedKoopa);
    }

    // -----------------------------------------------------------------------
    // World 1-5A: Starlight Ridge (Optional twilight bonus ridge before Boss!)
    // -----------------------------------------------------------------------
    fn build_starlight_ridge(&mut self) {
        self.fill_ground(0, 16, 10);
        self.fill_ground(60, 70, 10);
        self.fill_ground(114, LEVEL_COLS, 10);

        // Generous power-ups & coin ribbons along the twilight sky-bridges!
        self.set_tile(7, 7, Tile::QuestionPower);
        self.set_tile(8, 7, Tile::QuestionPower);
        self.set_tile(9, 7, Tile::QuestionOneUp);

        for col in 18..28 {
            self.set_tile(col, 8, Tile::Bridge);
        }
        self.place_coins(19, 8, 6);

        self.add_platform(PlatformSpawn::new(31 * 16, 7 * 16, 44, 30, 0, 96));

        for col in 37..48 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.place_coins(38, 9, 4);
        self.set_tile(42, 3, Tile::QuestionStar);

        self.add_platform(PlatformSpawn::new(52 * 16, 7 * 16, 44, 0, 26, 92));
        self.add_platform(PlatformSpawn::new(56 * 16, 8 * 16, 40, 0, -24, 92));

        self.checkpoint_col = 64;
        self.set_tile(64, 9, Tile::Checkpoint);
        self.set_tile(64, 8, Tile::Checkpoint);
        self.set_tile(67, 7, Tile::QuestionPower);

        for col in 73..85 {
            self.set_tile(col, 7, Tile::Bridge);
        }
        self.place_coins(74, 10, 5);

        self.add_platform(PlatformSpawn::new(89 * 16, 7 * 16, 44, 32, 0, 92));

        for col in 95..106 {
            self.set_tile(col, 6, Tile::Bridge);
        }
        self.set_tile(100, 3, Tile::QuestionOneUp);
        self.place_coins(96, 9, 4);

        self.add_platform(PlatformSpawn::new(109 * 16, 8 * 16, 44, 24, 0, 88));
        self.place_stairs_up(119, 4, 9);
        self.place_goal_gate(130, 10);

        self.add_enemy(22, 7, EnemySpawnKind::RedKoopa);
        self.add_enemy(41, 5, EnemySpawnKind::RedKoopa);
        self.add_enemy(45, 5, EnemySpawnKind::Spiny);
        self.add_enemy(78, 6, EnemySpawnKind::RedKoopa);
        self.add_enemy(82, 6, EnemySpawnKind::GreenKoopa);
        self.add_enemy(99, 5, EnemySpawnKind::Spiny);
        self.add_enemy(103, 5, EnemySpawnKind::RedKoopa);
        self.add_enemy(117, 9, EnemySpawnKind::Goomba);
    }
}
