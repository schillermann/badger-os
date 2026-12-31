//! 2D Mode-7 track maps, procedural tile textures, waypoints, item-box spawns, and scenery props
//! for Badger Kart (`#![no_std]`, zero-heap).

use badger_compositor::Color;

use crate::math::{atan2_u8, isqrt_u32, POS_SHIFT};

/// Logical surface width in pixels (16:9 widescreen Mode-7 aspect ratio).
pub const SURFACE_WIDTH: u32 = 320;
/// Logical surface height in pixels (16:9 fullscreen on 360p/720p/1080p; divides cleanly for
/// 2P and 2×2 4P splitscreen).
pub const SURFACE_HEIGHT: u32 = 180;

/// Track grid width in tiles (`64 × 16 = 1024` texels).
pub const TRACK_COLS: usize = 64;
/// Track grid height in tiles (`64 × 16 = 1024` texels).
pub const TRACK_ROWS: usize = 64;
/// Pixels (texels) per tile edge.
pub const TILE_PIXELS: i32 = 16;
/// World size in texels along each axis.
pub const WORLD_TEXELS: i32 = (TRACK_COLS as i32) * TILE_PIXELS;

/// Number of navigation waypoints per track loop.
pub const WAYPOINT_COUNT: usize = 16;
/// Maximum number of item boxes on a track.
pub const MAX_ITEM_BOXES: usize = 12;
/// Maximum number of trackside billboard scenery props.
pub const MAX_SCENERY_PROPS: usize = 20;
/// Maximum number of cheering spectator clusters flanking the start/finish straight.
pub const MAX_SPECTATORS: usize = 8;

/// Selectable racing circuits in the Badger Grand Prix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackId {
    /// Classic green meadow circuit (Mario Circuit style).
    BadgerCircuit,
    /// Golden desert circuit with sweeping S-curves.
    DuneDrift,
    /// Icy alpine lake circuit with slippery grip.
    FrostLake,
    /// Nighttime neon rainbow-style speedway.
    StarlightRaceway,
}

impl TrackId {
    /// All four Grand Prix circuits in cup order.
    pub const ALL: [Self; 4] = [
        Self::BadgerCircuit,
        Self::DuneDrift,
        Self::FrostLake,
        Self::StarlightRaceway,
    ];

    /// Zero-based index into [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::BadgerCircuit => 0,
            Self::DuneDrift => 1,
            Self::FrostLake => 2,
            Self::StarlightRaceway => 3,
        }
    }

    /// Next circuit in cyclic order.
    #[must_use]
    pub const fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous circuit in cyclic order.
    #[must_use]
    pub const fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// English display name.
    #[must_use]
    pub const fn name_en(self) -> &'static str {
        match self {
            Self::BadgerCircuit => "BADGER CIRCUIT",
            Self::DuneDrift => "DUNE DRIFT",
            Self::FrostLake => "FROST LAKE",
            Self::StarlightRaceway => "STARLIGHT WAY",
        }
    }

    /// German display name.
    #[must_use]
    pub const fn name_de(self) -> &'static str {
        match self {
            Self::BadgerCircuit => "DACHS-RING",
            Self::DuneDrift => "DUENEN-DRIFT",
            Self::FrostLake => "FROST-SEE",
            Self::StarlightRaceway => "STERNENBAHN",
        }
    }

    /// Whether this circuit has icy low-traction road physics.
    #[must_use]
    pub const fn is_icy(self) -> bool {
        matches!(self, Self::FrostLake)
    }

    /// Theme color palette for sky, horizon, road, offroad, curbs, and scenery.
    #[must_use]
    pub const fn theme(self) -> TrackTheme {
        match self {
            Self::BadgerCircuit => TrackTheme {
                sky_top: Color::rgb(44, 128, 232),
                sky_horizon: Color::rgb(168, 224, 252),
                hill_far: Color::rgb(64, 148, 96),
                hill_near: Color::rgb(36, 118, 54),
                road_a: Color::rgb(82, 86, 98),
                road_b: Color::rgb(74, 78, 90),
                offroad_a: Color::rgb(46, 152, 54),
                offroad_b: Color::rgb(38, 134, 46),
                curb_a: Color::rgb(228, 44, 44),
                curb_b: Color::rgb(246, 246, 246),
                wall: Color::rgb(212, 168, 96),
                prop_primary: Color::rgb(24, 108, 38),
                prop_trunk: Color::rgb(120, 74, 38),
                night_stars: false,
            },
            Self::DuneDrift => TrackTheme {
                sky_top: Color::rgb(52, 112, 208),
                sky_horizon: Color::rgb(248, 212, 148),
                hill_far: Color::rgb(198, 146, 78),
                hill_near: Color::rgb(172, 116, 52),
                road_a: Color::rgb(154, 126, 94),
                road_b: Color::rgb(142, 114, 84),
                offroad_a: Color::rgb(226, 184, 98),
                offroad_b: Color::rgb(210, 166, 84),
                curb_a: Color::rgb(232, 112, 32),
                curb_b: Color::rgb(248, 236, 204),
                wall: Color::rgb(138, 92, 56),
                prop_primary: Color::rgb(48, 144, 62),
                prop_trunk: Color::rgb(34, 106, 46),
                night_stars: false,
            },
            Self::FrostLake => TrackTheme {
                sky_top: Color::rgb(38, 76, 148),
                sky_horizon: Color::rgb(202, 232, 250),
                hill_far: Color::rgb(144, 184, 218),
                hill_near: Color::rgb(110, 154, 198),
                road_a: Color::rgb(132, 188, 224),
                road_b: Color::rgb(118, 174, 214),
                offroad_a: Color::rgb(224, 238, 248),
                offroad_b: Color::rgb(206, 226, 242),
                curb_a: Color::rgb(36, 104, 216),
                curb_b: Color::rgb(244, 250, 255),
                wall: Color::rgb(96, 134, 172),
                prop_primary: Color::rgb(42, 116, 94),
                prop_trunk: Color::rgb(110, 80, 56),
                night_stars: false,
            },
            Self::StarlightRaceway => TrackTheme {
                sky_top: Color::rgb(10, 10, 34),
                sky_horizon: Color::rgb(48, 24, 88),
                hill_far: Color::rgb(34, 20, 74),
                hill_near: Color::rgb(22, 14, 52),
                road_a: Color::rgb(52, 48, 86),
                road_b: Color::rgb(44, 40, 74),
                offroad_a: Color::rgb(16, 14, 34),
                offroad_b: Color::rgb(22, 18, 44),
                curb_a: Color::rgb(248, 64, 184),
                curb_b: Color::rgb(56, 236, 248),
                wall: Color::rgb(250, 212, 48),
                prop_primary: Color::rgb(64, 228, 255),
                prop_trunk: Color::rgb(164, 64, 232),
                night_stars: true,
            },
        }
    }
}

/// Visual theme colors for one racing circuit.
#[derive(Clone, Copy, Debug)]
pub struct TrackTheme {
    pub sky_top: Color,
    pub sky_horizon: Color,
    pub hill_far: Color,
    pub hill_near: Color,
    pub road_a: Color,
    pub road_b: Color,
    pub offroad_a: Color,
    pub offroad_b: Color,
    pub curb_a: Color,
    pub curb_b: Color,
    pub wall: Color,
    pub prop_primary: Color,
    pub prop_trunk: Color,
    pub night_stars: bool,
}

/// Surface type of a single `16×16` tile on the 2D Mode-7 map.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TileKind {
    /// Slow grass/sand/snow/void outside the road.
    Offroad = 0,
    /// Full-speed asphalt/ice/starlight road surface.
    Road = 1,
    /// Alternating red/white or themed rumble curb.
    Curb = 2,
    /// Checkered start/finish line.
    StartLine = 3,
    /// Glowing turbo chevron boost pad.
    BoostPad = 4,
    /// Solid outer barrier wall.
    Wall = 5,
}

impl TileKind {
    #[must_use]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Road,
            2 => Self::Curb,
            3 => Self::StartLine,
            4 => Self::BoostPad,
            5 => Self::Wall,
            _ => Self::Offroad,
        }
    }

    /// Returns `true` for high-grip drivable road surfaces.
    #[must_use]
    pub const fn is_road(self) -> bool {
        matches!(
            self,
            Self::Road | Self::Curb | Self::StartLine | Self::BoostPad
        )
    }
}

/// World-space navigation waypoint (in texels, `0..WORLD_TEXELS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waypoint {
    pub x: i32,
    pub y: i32,
}

impl Waypoint {
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// X coordinate in `Q8` fixed-point world units.
    #[must_use]
    pub const fn x_q8(self) -> i32 {
        self.x << POS_SHIFT
    }

    /// Y coordinate in `Q8` fixed-point world units.
    #[must_use]
    pub const fn y_q8(self) -> i32 {
        self.y << POS_SHIFT
    }
}

/// Fixed world position of a respawning item box (in texels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemBoxSpawn {
    pub x: i32,
    pub y: i32,
}

impl ItemBoxSpawn {
    #[must_use]
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// Trackside 2D billboard scenery prop (tree, cactus, pillar).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SceneryProp {
    pub x: i32,
    pub y: i32,
    pub variant: u8,
}

impl SceneryProp {
    #[must_use]
    pub const fn new(x: i32, y: i32, variant: u8) -> Self {
        Self { x, y, variant }
    }
}

/// World-space left and right pillar anchors for the overhead start/finish gantry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinishGantry {
    pub left_x: i32,
    pub left_y: i32,
    pub right_x: i32,
    pub right_y: i32,
}

impl FinishGantry {
    #[must_use]
    pub const fn new(left_x: i32, left_y: i32, right_x: i32, right_y: i32) -> Self {
        Self {
            left_x,
            left_y,
            right_x,
            right_y,
        }
    }
}

/// Trackside cheering spectator cluster flanking the start/finish straight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpectatorStand {
    pub x: i32,
    pub y: i32,
    pub variant: u8,
}

impl SpectatorStand {
    #[must_use]
    pub const fn new(x: i32, y: i32, variant: u8) -> Self {
        Self { x, y, variant }
    }
}

/// Projected progress along the closed track loop returned by [`TrackMap::sector_at`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackSector {
    index: u8,
    along_q8: u8,
}

impl TrackSector {
    /// Creates an immutable sector projection (`index` in `0..WAYPOINT_COUNT`, `along_q8` in `0..=255`).
    #[must_use]
    pub const fn new(index: u8, along_q8: u8) -> Self {
        Self { index, along_q8 }
    }

    /// Zero-based waypoint segment index (`0..WAYPOINT_COUNT`), where segment `i` runs from
    /// waypoint `i` toward waypoint `(i + 1) % WAYPOINT_COUNT`.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.index
    }

    /// Normalized progress along this segment (`0..=255`, where `0` is at waypoint `index`
    /// and `255` is at the next waypoint).
    #[must_use]
    pub const fn along_q8(self) -> u8 {
        self.along_q8
    }

    /// Lookahead waypoint index for AI steering along this segment.
    #[must_use]
    pub const fn lookahead_waypoint(self) -> u8 {
        let step = if self.along_q8 >= 120 { 2 } else { 1 };
        ((self.index as usize + step) % WAYPOINT_COUNT) as u8
    }
}

/// Generated 2D track grid + waypoints + spawns (~4.4 KiB, zero-heap).
#[derive(Clone, Copy)]
pub struct TrackMap {
    id: TrackId,
    tiles: [u8; TRACK_COLS * TRACK_ROWS],
    waypoints: [Waypoint; WAYPOINT_COUNT],
    item_boxes: [ItemBoxSpawn; MAX_ITEM_BOXES],
    item_box_count: usize,
    props: [SceneryProp; MAX_SCENERY_PROPS],
    prop_count: usize,
    finish_gantry: FinishGantry,
    spectators: [SpectatorStand; MAX_SPECTATORS],
    spectator_count: usize,
    start_angle: u8,
}

impl TrackMap {
    /// Generates the deterministic 2D Mode-7 map for `id`.
    #[must_use]
    pub fn generate(id: TrackId) -> Self {
        let waypoints = track_waypoints(id);
        let mut tiles = [TileKind::Offroad as u8; TRACK_COLS * TRACK_ROWS];

        // Outer stadium wall border (2 tiles thick).
        for row in 0..TRACK_ROWS {
            for col in 0..TRACK_COLS {
                if !(2..TRACK_ROWS - 2).contains(&row) || !(2..TRACK_COLS - 2).contains(&col) {
                    tiles[row * TRACK_COLS + col] = TileKind::Wall as u8;
                }
            }
        }

        // Rasterize closed-loop road and curb band from waypoint segments.
        let road_half_w: i32 = match id {
            TrackId::BadgerCircuit => 58,
            TrackId::DuneDrift => 54,
            TrackId::FrostLake => 52,
            TrackId::StarlightRaceway => 50,
        };
        let curb_half_w: i32 = road_half_w + 13;

        for row in 2..(TRACK_ROWS - 2) {
            let cy = (row as i32) * TILE_PIXELS + TILE_PIXELS / 2;
            for col in 2..(TRACK_COLS - 2) {
                let cx = (col as i32) * TILE_PIXELS + TILE_PIXELS / 2;
                let dist = min_dist_to_loop(&waypoints, cx, cy);
                if dist <= road_half_w {
                    tiles[row * TRACK_COLS + col] = TileKind::Road as u8;
                } else if dist <= curb_half_w {
                    tiles[row * TRACK_COLS + col] = TileKind::Curb as u8;
                }
            }
        }

        // Stamp checkered start/finish line near waypoint 0 perpendicular to start heading.
        let wp0 = waypoints[0];
        let wp1 = waypoints[1];
        let start_dx = wp1.x - wp0.x;
        let start_dy = wp1.y - wp0.y;
        let start_len = isqrt_u32((start_dx * start_dx + start_dy * start_dy) as u32).max(1) as i32;
        let start_angle = atan2_u8(start_dy, start_dx);
        stamp_band(&mut tiles, wp0, wp1, road_half_w, 12, TileKind::StartLine);

        // Anchor the overhead start/finish gantry pillars on the left and right curb edges.
        let gantry_half_span = road_half_w + 10;
        let right_x = wp0.x + (-start_dy * gantry_half_span) / start_len;
        let right_y = wp0.y + (start_dx * gantry_half_span) / start_len;
        let left_x = wp0.x - (-start_dy * gantry_half_span) / start_len;
        let left_y = wp0.y - (start_dx * gantry_half_span) / start_len;
        let finish_gantry = FinishGantry::new(left_x, left_y, right_x, right_y);

        // Place cheering spectators along both left and right sides of the start/finish straight.
        let mut spectators = [SpectatorStand::new(0, 0, 0); MAX_SPECTATORS];
        let mut spectator_count = 0usize;
        let crowd_lat = curb_half_w + 18;
        for (row_idx, &along) in [-24i32, 6, 36, 66].iter().enumerate() {
            let base_x = wp0.x + (start_dx * along) / start_len;
            let base_y = wp0.y + (start_dy * along) / start_len;
            for (side_idx, side) in [-1i32, 1].iter().enumerate() {
                if spectator_count >= MAX_SPECTATORS {
                    break;
                }
                let sx = base_x + (-start_dy * side * crowd_lat) / start_len;
                let sy = base_y + (start_dx * side * crowd_lat) / start_len;
                if sx > 44 && sx < WORLD_TEXELS - 44 && sy > 44 && sy < WORLD_TEXELS - 44 {
                    let tc = (sx / TILE_PIXELS) as usize;
                    let tr = (sy / TILE_PIXELS) as usize;
                    if TileKind::from_u8(tiles[tr * TRACK_COLS + tc]) == TileKind::Offroad {
                        let variant = ((row_idx * 2 + side_idx) % 4) as u8;
                        spectators[spectator_count] = SpectatorStand::new(sx, sy, variant);
                        spectator_count += 1;
                    }
                }
            }
        }

        // Stamp 3 turbo boost pads around the circuit.
        for &idx in &[4usize, 9, 13] {
            let a = waypoints[idx];
            let b = waypoints[(idx + 1) % WAYPOINT_COUNT];
            let mid = Waypoint::new((a.x + b.x) / 2, (a.y + b.y) / 2);
            stamp_band(&mut tiles, mid, b, 24, 18, TileKind::BoostPad);
        }

        // Place 3 rows of 4 item boxes across the road.
        let mut item_boxes = [ItemBoxSpawn::new(0, 0); MAX_ITEM_BOXES];
        let mut item_box_count = 0usize;
        for &wp_idx in &[3usize, 7, 11] {
            let a = waypoints[wp_idx];
            let b = waypoints[(wp_idx + 1) % WAYPOINT_COUNT];
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
            // Perpendicular unit vector scaled to road width.
            let px = -dy;
            let py = dx;
            for offset in [-32i32, -11, 11, 32] {
                if item_box_count < MAX_ITEM_BOXES {
                    let ix = a.x + (px * offset) / len;
                    let iy = a.y + (py * offset) / len;
                    item_boxes[item_box_count] = ItemBoxSpawn::new(ix, iy);
                    item_box_count += 1;
                }
            }
        }

        // Place trackside billboard scenery props strictly on Offroad tiles (skip waypoint 0 so
        // trees/pylons never overlap the start/finish gantry or cheering spectators).
        let mut props = [SceneryProp::new(0, 0, 0); MAX_SCENERY_PROPS];
        let mut prop_count = 0usize;
        for (i, &wp) in waypoints.iter().enumerate().skip(1) {
            let next = waypoints[(i + 1) % WAYPOINT_COUNT];
            let dx = next.x - wp.x;
            let dy = next.y - wp.y;
            let len = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
            let side = if i % 2 == 0 { 1 } else { -1 };
            let px = wp.x + (-dy * side * (curb_half_w + 34)) / len;
            let py = wp.y + (dx * side * (curb_half_w + 34)) / len;
            if prop_count < MAX_SCENERY_PROPS
                && px > 48
                && px < WORLD_TEXELS - 48
                && py > 48
                && py < WORLD_TEXELS - 48
            {
                let tc = (px / TILE_PIXELS) as usize;
                let tr = (py / TILE_PIXELS) as usize;
                if TileKind::from_u8(tiles[tr * TRACK_COLS + tc]) == TileKind::Offroad {
                    props[prop_count] = SceneryProp::new(px, py, (i % 3) as u8);
                    prop_count += 1;
                }
            }
        }

        Self {
            id,
            tiles,
            waypoints,
            item_boxes,
            item_box_count,
            props,
            prop_count,
            finish_gantry,
            spectators,
            spectator_count,
            start_angle,
        }
    }

    #[must_use]
    pub const fn id(&self) -> TrackId {
        self.id
    }

    #[must_use]
    pub const fn theme(&self) -> TrackTheme {
        self.id.theme()
    }

    #[must_use]
    pub const fn start_angle(&self) -> u8 {
        self.start_angle
    }

    #[must_use]
    pub const fn waypoints(&self) -> &[Waypoint; WAYPOINT_COUNT] {
        &self.waypoints
    }

    /// Projects world texel `(x_texel, y_texel)` onto the closest closed-loop track segment,
    /// returning the segment index (`0..WAYPOINT_COUNT`) and normalized progress (`0..=255`).
    #[must_use]
    pub fn sector_at(&self, x_texel: i32, y_texel: i32) -> TrackSector {
        let mut best_dist_sq = i64::MAX;
        let mut best_idx = 0usize;
        let mut best_along = 0u8;
        for i in 0..WAYPOINT_COUNT {
            let a = self.waypoints[i];
            let b = self.waypoints[(i + 1) % WAYPOINT_COUNT];
            let (dist_sq, along_q8) = project_onto_segment(x_texel, y_texel, a.x, a.y, b.x, b.y);
            if dist_sq < best_dist_sq {
                best_dist_sq = dist_sq;
                best_idx = i;
                best_along = along_q8;
            }
        }
        TrackSector::new(best_idx as u8, best_along)
    }

    /// Returns the forward track heading (`0..256`) of the waypoint segment closest to `(x, y)`.
    #[must_use]
    pub fn forward_angle_at(&self, x_texel: i32, y_texel: i32) -> u8 {
        let best_idx = usize::from(self.sector_at(x_texel, y_texel).index());
        let a = self.waypoints[best_idx];
        let b = self.waypoints[(best_idx + 1) % WAYPOINT_COUNT];
        atan2_u8(b.y - a.y, b.x - a.x)
    }

    #[must_use]
    pub fn item_boxes(&self) -> &[ItemBoxSpawn] {
        &self.item_boxes[..self.item_box_count]
    }

    #[must_use]
    pub fn props(&self) -> &[SceneryProp] {
        &self.props[..self.prop_count]
    }

    #[must_use]
    pub const fn finish_gantry(&self) -> FinishGantry {
        self.finish_gantry
    }

    #[must_use]
    pub fn spectators(&self) -> &[SpectatorStand] {
        &self.spectators[..self.spectator_count]
    }

    /// Returns the starting grid position `(x_q8, y_q8, angle_q8)` for racer `slot` (`0..8`)
    /// arranged in a 2-column staggered F1/SNES grid behind the start line.
    #[must_use]
    pub fn start_grid_pose(&self, slot: usize) -> (i32, i32, u16) {
        let wp0 = self.waypoints[0];
        let wp1 = self.waypoints[1];
        let dx = wp1.x - wp0.x;
        let dy = wp1.y - wp0.y;
        let len = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
        let row = (slot / 2) as i32;
        let stagger = if slot % 2 == 1 { 10 } else { 0 };
        let back = 18 + row * 22 + stagger;
        let lateral = if slot % 2 == 0 { -16 } else { 16 };
        let x = wp0.x - (dx * back) / len + (-dy * lateral) / len;
        let y = wp0.y - (dy * back) / len + (dx * lateral) / len;
        (
            x << POS_SHIFT,
            y << POS_SHIFT,
            u16::from(self.start_angle) << 8,
        )
    }

    /// Returns the [`TileKind`] at world texel `(tx, ty)`.
    #[must_use]
    #[inline]
    pub fn tile_at_texel(&self, tx: i32, ty: i32) -> TileKind {
        if tx < 0 || ty < 0 || tx >= WORLD_TEXELS || ty >= WORLD_TEXELS {
            return TileKind::Wall;
        }
        let col = (tx >> 4) as usize;
        let row = (ty >> 4) as usize;
        TileKind::from_u8(self.tiles[row * TRACK_COLS + col])
    }

    /// Fast procedural texel sampler for Mode-7 floor scanlines.
    #[must_use]
    #[inline]
    pub fn sample_texel(&self, tx: i32, ty: i32, theme: &TrackTheme) -> Color {
        if tx < 0 || ty < 0 || tx >= WORLD_TEXELS || ty >= WORLD_TEXELS {
            let checker = (((tx >> 4) ^ (ty >> 4)) & 1) == 0;
            return if checker {
                theme.offroad_a
            } else {
                theme.offroad_b
            };
        }
        let col = (tx >> 4) as usize;
        let row = (ty >> 4) as usize;
        let lx = tx & 15;
        let ly = ty & 15;
        let tile = TileKind::from_u8(self.tiles[row * TRACK_COLS + col]);
        match tile {
            TileKind::Road => {
                // Subtle asphalt grain + center dashed lane cue.
                let grain = ((lx ^ ly) & 3) == 0;
                if grain {
                    theme.road_b
                } else {
                    theme.road_a
                }
            }
            TileKind::Curb => {
                if ((col + row) & 1) == 0 {
                    theme.curb_a
                } else {
                    theme.curb_b
                }
            }
            TileKind::StartLine => {
                let checker = (((lx >> 2) ^ (ly >> 2)) & 1) == 0;
                if checker {
                    Color::rgb(248, 248, 250)
                } else {
                    Color::rgb(24, 24, 30)
                }
            }
            TileKind::BoostPad => {
                let chevron = ((lx - 8).abs() + (ly & 7)) & 7;
                if chevron < 3 {
                    Color::rgb(255, 224, 42)
                } else if chevron < 5 {
                    Color::rgb(255, 118, 24)
                } else {
                    Color::rgb(46, 212, 255)
                }
            }
            TileKind::Wall => {
                let stripe = (((col + row) & 1) == 0) ^ (ly < 4);
                if stripe {
                    theme.wall
                } else {
                    Color::rgb(
                        theme.wall.red().saturating_sub(38),
                        theme.wall.green().saturating_sub(38),
                        theme.wall.blue().saturating_sub(38),
                    )
                }
            }
            TileKind::Offroad => {
                let patch = (((col ^ row) & 1) == 0) ^ (((lx + ly) & 7) == 0);
                if patch {
                    theme.offroad_a
                } else {
                    theme.offroad_b
                }
            }
        }
    }
}

fn track_waypoints(id: TrackId) -> [Waypoint; WAYPOINT_COUNT] {
    match id {
        TrackId::BadgerCircuit => [
            Waypoint::new(220, 560),
            Waypoint::new(220, 320),
            Waypoint::new(260, 180),
            Waypoint::new(420, 150),
            Waypoint::new(640, 160),
            Waypoint::new(810, 210),
            Waypoint::new(850, 360),
            Waypoint::new(770, 480),
            Waypoint::new(620, 490),
            Waypoint::new(560, 590),
            Waypoint::new(680, 700),
            Waypoint::new(820, 760),
            Waypoint::new(760, 860),
            Waypoint::new(520, 870),
            Waypoint::new(310, 840),
            Waypoint::new(220, 720),
        ],
        TrackId::DuneDrift => [
            Waypoint::new(200, 620),
            Waypoint::new(190, 360),
            Waypoint::new(280, 190),
            Waypoint::new(480, 170),
            Waypoint::new(600, 290),
            Waypoint::new(760, 220),
            Waypoint::new(860, 320),
            Waypoint::new(840, 520),
            Waypoint::new(700, 600),
            Waypoint::new(760, 760),
            Waypoint::new(660, 870),
            Waypoint::new(470, 840),
            Waypoint::new(420, 680),
            Waypoint::new(320, 760),
            Waypoint::new(220, 820),
            Waypoint::new(190, 730),
        ],
        TrackId::FrostLake => [
            Waypoint::new(210, 520),
            Waypoint::new(210, 260),
            Waypoint::new(340, 160),
            Waypoint::new(560, 160),
            Waypoint::new(790, 190),
            Waypoint::new(860, 330),
            Waypoint::new(740, 430),
            Waypoint::new(540, 390),
            Waypoint::new(460, 510),
            Waypoint::new(640, 580),
            Waypoint::new(840, 640),
            Waypoint::new(820, 820),
            Waypoint::new(620, 860),
            Waypoint::new(400, 850),
            Waypoint::new(240, 790),
            Waypoint::new(200, 660),
        ],
        TrackId::StarlightRaceway => [
            Waypoint::new(190, 580),
            Waypoint::new(190, 290),
            Waypoint::new(290, 160),
            Waypoint::new(510, 150),
            Waypoint::new(730, 160),
            Waypoint::new(860, 270),
            Waypoint::new(860, 470),
            Waypoint::new(720, 540),
            Waypoint::new(520, 470),
            Waypoint::new(420, 570),
            Waypoint::new(580, 670),
            Waypoint::new(820, 720),
            Waypoint::new(790, 860),
            Waypoint::new(540, 870),
            Waypoint::new(290, 850),
            Waypoint::new(190, 730),
        ],
    }
}

fn min_dist_to_loop(waypoints: &[Waypoint; WAYPOINT_COUNT], px: i32, py: i32) -> i32 {
    let mut best = i32::MAX;
    for i in 0..WAYPOINT_COUNT {
        let a = waypoints[i];
        let b = waypoints[(i + 1) % WAYPOINT_COUNT];
        let d = dist_to_segment(px, py, a.x, a.y, b.x, b.y);
        if d < best {
            best = d;
        }
    }
    best
}

fn project_onto_segment(px: i32, py: i32, ax: i32, ay: i32, bx: i32, by: i32) -> (i64, u8) {
    let abx = i64::from(bx - ax);
    let aby = i64::from(by - ay);
    let len_sq = abx * abx + aby * aby;
    if len_sq == 0 {
        let dx = i64::from(px - ax);
        let dy = i64::from(py - ay);
        return (dx * dx + dy * dy, 0);
    }
    let apx = i64::from(px - ax);
    let apy = i64::from(py - ay);
    let t_num = (apx * abx + apy * aby).clamp(0, len_sq);
    let cx = i64::from(ax) + (abx * t_num) / len_sq;
    let cy = i64::from(ay) + (aby * t_num) / len_sq;
    let dx = i64::from(px) - cx;
    let dy = i64::from(py) - cy;
    let along_q8 = ((t_num * 255) / len_sq).clamp(0, 255) as u8;
    (dx * dx + dy * dy, along_q8)
}

fn dist_to_segment(px: i32, py: i32, ax: i32, ay: i32, bx: i32, by: i32) -> i32 {
    let (dist_sq, _) = project_onto_segment(px, py, ax, ay, bx, by);
    isqrt_u32(dist_sq.min(i64::from(u32::MAX)) as u32) as i32
}

fn stamp_band(
    tiles: &mut [u8; TRACK_COLS * TRACK_ROWS],
    center: Waypoint,
    toward: Waypoint,
    half_width: i32,
    half_depth: i32,
    kind: TileKind,
) {
    let dx = toward.x - center.x;
    let dy = toward.y - center.y;
    let len = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
    for row in 2..(TRACK_ROWS - 2) {
        let cy = (row as i32) * TILE_PIXELS + TILE_PIXELS / 2;
        for col in 2..(TRACK_COLS - 2) {
            let cx = (col as i32) * TILE_PIXELS + TILE_PIXELS / 2;
            let rx = cx - center.x;
            let ry = cy - center.y;
            let along = (rx * dx + ry * dy) / len;
            let across = (rx * (-dy) + ry * dx) / len;
            if along.abs() <= half_depth
                && across.abs() <= half_width
                && TileKind::from_u8(tiles[row * TRACK_COLS + col]).is_road()
            {
                tiles[row * TRACK_COLS + col] = kind as u8;
            }
        }
    }
}
