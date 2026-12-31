//! 2D Mode-7 futuristic anti-gravity circuit maps, procedural tile textures, Dash-Plates,
//! Pit-Zones, Jump-Plates, Energy Guardrails, waypoints, and trackside cyber-pylons
//! (`#![no_std]`, zero-heap, zero-float).

use badger_compositor::Color;

use crate::math::{atan2_u8, isqrt_u32, POS_SHIFT};

/// Logical surface width in pixels (16:9 widescreen Mode-7 aspect ratio).
pub const SURFACE_WIDTH: u32 = 320;
/// Logical surface height in pixels (divides cleanly into 1P `320×180`, 2P `320×89`, 4P `159×89`).
pub const SURFACE_HEIGHT: u32 = 180;

/// Track grid width in tiles (`64 × 16 = 1024` texels).
pub const TRACK_COLS: usize = 64;
/// Track grid height in tiles (`64 × 16 = 1024` texels).
pub const TRACK_ROWS: usize = 64;
/// Texels per tile edge.
pub const TILE_PIXELS: i32 = 16;
/// World size in texels along each axis.
pub const WORLD_TEXELS: i32 = (TRACK_COLS as i32) * TILE_PIXELS;

/// Number of navigation waypoints per track loop.
pub const WAYPOINT_COUNT: usize = 16;
/// Maximum number of trackside cyber-pylon / billboard props.
pub const MAX_PYLONS: usize = 20;

/// Selectable anti-gravity circuits in the Badger Zero Grand Prix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrackId {
    /// Neon cyber-metropolis speedway with wide turns and long Pit-Lane (Mute City tribute).
    NeonCity,
    /// High-speed azure highway suspended over an ocean with Dash-Plate chains (Big Blue tribute).
    CobaltOcean,
    /// Sun-baked desert canyon with tight hairpins and narrow bridges (Sand Ocean tribute).
    SandstormCanyon,
    /// Volcanic cyber-core finale with ice/rough hazard strips and jump ramps (Fire Field tribute).
    MagmaCore,
}

impl TrackId {
    /// All four Grand Prix circuits in cup order.
    pub const ALL: [Self; 4] = [
        Self::NeonCity,
        Self::CobaltOcean,
        Self::SandstormCanyon,
        Self::MagmaCore,
    ];

    /// Zero-based index into [`Self::ALL`].
    #[must_use]
    pub const fn index(self) -> usize {
        match self {
            Self::NeonCity => 0,
            Self::CobaltOcean => 1,
            Self::SandstormCanyon => 2,
            Self::MagmaCore => 3,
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
            Self::NeonCity => "NEON CITY",
            Self::CobaltOcean => "COBALT OCEAN",
            Self::SandstormCanyon => "SANDSTORM CANYON",
            Self::MagmaCore => "MAGMA CORE",
        }
    }

    /// German display name.
    #[must_use]
    pub const fn name_de(self) -> &'static str {
        match self {
            Self::NeonCity => "NEON-STADT",
            Self::CobaltOcean => "KOBALT-OZEAN",
            Self::SandstormCanyon => "SANDSTURM-CANYON",
            Self::MagmaCore => "MAGMA-KERN",
        }
    }

    /// Visual theme palette for this circuit.
    #[must_use]
    pub const fn theme(self) -> TrackTheme {
        match self {
            Self::NeonCity => TrackTheme {
                sky_top: Color::rgb(10, 12, 34),
                sky_horizon: Color::rgb(46, 22, 78),
                skyline_far: Color::rgb(26, 20, 62),
                skyline_near: Color::rgb(18, 28, 68),
                skyline_glow: Color::rgb(52, 232, 255),
                void_a: Color::rgb(14, 18, 36),
                void_b: Color::rgb(20, 26, 52),
                road_a: Color::rgb(54, 62, 78),
                road_b: Color::rgb(46, 54, 70),
                road_stripe: Color::rgb(78, 238, 255),
                rail_a: Color::rgb(255, 64, 178),
                rail_b: Color::rgb(64, 240, 255),
            },
            Self::CobaltOcean => TrackTheme {
                sky_top: Color::rgb(14, 62, 138),
                sky_horizon: Color::rgb(82, 178, 248),
                skyline_far: Color::rgb(28, 108, 184),
                skyline_near: Color::rgb(18, 86, 158),
                skyline_glow: Color::rgb(190, 244, 255),
                void_a: Color::rgb(14, 82, 156),
                void_b: Color::rgb(22, 104, 186),
                road_a: Color::rgb(62, 78, 98),
                road_b: Color::rgb(52, 68, 88),
                road_stripe: Color::rgb(255, 226, 72),
                rail_a: Color::rgb(48, 224, 255),
                rail_b: Color::rgb(240, 250, 255),
            },
            Self::SandstormCanyon => TrackTheme {
                sky_top: Color::rgb(112, 46, 28),
                sky_horizon: Color::rgb(244, 166, 76),
                skyline_far: Color::rgb(164, 84, 42),
                skyline_near: Color::rgb(126, 62, 32),
                skyline_glow: Color::rgb(255, 214, 118),
                void_a: Color::rgb(154, 96, 46),
                void_b: Color::rgb(138, 84, 38),
                road_a: Color::rgb(78, 72, 68),
                road_b: Color::rgb(68, 62, 58),
                road_stripe: Color::rgb(255, 172, 48),
                rail_a: Color::rgb(255, 136, 36),
                rail_b: Color::rgb(255, 228, 128),
            },
            Self::MagmaCore => TrackTheme {
                sky_top: Color::rgb(32, 8, 12),
                sky_horizon: Color::rgb(156, 34, 20),
                skyline_far: Color::rgb(74, 18, 16),
                skyline_near: Color::rgb(48, 12, 14),
                skyline_glow: Color::rgb(255, 118, 32),
                void_a: Color::rgb(82, 18, 12),
                void_b: Color::rgb(124, 34, 16),
                road_a: Color::rgb(52, 48, 56),
                road_b: Color::rgb(44, 40, 48),
                road_stripe: Color::rgb(255, 86, 44),
                rail_a: Color::rgb(255, 68, 36),
                rail_b: Color::rgb(255, 208, 64),
            },
        }
    }
}

/// Color palette for a Mode-7 circuit theme.
#[derive(Clone, Copy, Debug)]
pub struct TrackTheme {
    pub sky_top: Color,
    pub sky_horizon: Color,
    pub skyline_far: Color,
    pub skyline_near: Color,
    pub skyline_glow: Color,
    pub void_a: Color,
    pub void_b: Color,
    pub road_a: Color,
    pub road_b: Color,
    pub road_stripe: Color,
    pub rail_a: Color,
    pub rail_b: Color,
}

/// Surface type of one `16×16`-texel circuit tile.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileKind {
    /// Off-track void/abyss (grounded craft bounce off Energy Guardrails at the border).
    Void = 0,
    /// Standard high-grip anti-gravity metallic track surface.
    Road = 1,
    /// Checkered start/finish line.
    Finish = 2,
    /// Glowing Dash-Plate: instant speed boost without shield drain.
    DashPlate = 3,
    /// Glowing Pit-Zone: rapidly recharges craft shield energy.
    PitZone = 4,
    /// Jump-Plate ramp: launches hover-craft airborne over gaps and hazards.
    JumpPlate = 5,
    /// Low-traction glazed ice strip: wider hover drift.
    Ice = 6,
    /// Rough corrugated energy hazard strip: slows grounded craft and drains minor shield.
    Rough = 7,
    /// Glowing Energy Guardrail bordering the track edge.
    Guardrail = 8,
}

impl TileKind {
    /// Whether this tile is drivable track surface (not void or guardrail).
    #[must_use]
    pub const fn is_track(self) -> bool {
        !matches!(self, Self::Void | Self::Guardrail)
    }
}

/// One navigation waypoint along the track centerline (in world texels).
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
}

/// Overhead start/finish gantry arch coordinates in world texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FinishGantry {
    pub left_x: i32,
    pub left_y: i32,
    pub right_x: i32,
    pub right_y: i32,
}

/// Trackside cyber-pylon billboard coordinate in world texels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackPylon {
    pub x: i32,
    pub y: i32,
    pub accent_alt: bool,
}

/// Compact, zero-heap, procedurally rasterized Mode-7 anti-gravity circuit.
#[derive(Clone)]
pub struct TrackMap {
    id: TrackId,
    tiles: [TileKind; TRACK_COLS * TRACK_ROWS],
    waypoints: [Waypoint; WAYPOINT_COUNT],
    start_angle: u8,
    finish_gantry: FinishGantry,
    pylons: [Option<TrackPylon>; MAX_PYLONS],
    pylon_count: usize,
}

impl TrackMap {
    /// Builds the specified Grand Prix circuit deterministically without heap allocation.
    #[must_use]
    pub fn build(id: TrackId) -> Self {
        let waypoints = track_waypoints(id);
        let half_width: i32 = match id {
            TrackId::NeonCity => 4,
            TrackId::CobaltOcean => 4,
            TrackId::SandstormCanyon => 3,
            TrackId::MagmaCore => 3,
        };
        let mut tiles = [TileKind::Void; TRACK_COLS * TRACK_ROWS];

        // Rasterize smooth closed-loop road ribbons between consecutive waypoints.
        for i in 0..WAYPOINT_COUNT {
            let a = waypoints[i];
            let b = waypoints[(i + 1) % WAYPOINT_COUNT];
            let seg_half = if id == TrackId::SandstormCanyon && (i == 6 || i == 7 || i == 11) {
                2 // Narrow canyon bridges!
            } else {
                half_width
            };
            paint_road_segment(&mut tiles, a, b, seg_half);
        }

        // Paint glowing Energy Guardrails around all road edges.
        let snapshot = tiles;
        for row in 1..(TRACK_ROWS - 1) {
            for col in 1..(TRACK_COLS - 1) {
                let idx = row * TRACK_COLS + col;
                if snapshot[idx] == TileKind::Void {
                    let mut touches_road = false;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nr = (row as i32 + dy) as usize;
                            let nc = (col as i32 + dx) as usize;
                            if snapshot[nr * TRACK_COLS + nc].is_track() {
                                touches_road = true;
                            }
                        }
                    }
                    if touches_road {
                        tiles[idx] = TileKind::Guardrail;
                    }
                }
            }
        }

        // Compute start direction from waypoint 0 -> waypoint 1.
        let wp0 = waypoints[0];
        let wp1 = waypoints[1];
        let start_angle = atan2_u8(wp1.y - wp0.y, wp1.x - wp0.x);

        // Stamp Finish line across the start straight near waypoint 0.
        let finish_center = Waypoint::new((wp0.x * 3 + wp1.x) / 4, (wp0.y * 3 + wp1.y) / 4);
        stamp_band(
            &mut tiles,
            finish_center,
            start_angle,
            half_width,
            TileKind::Finish,
        );

        // Stamp Pit-Zone along the segment right before Start/Finish (waypoint 15 -> 0)
        // on the outer half of the road so racers can recharge shields every lap!
        let wp_last = waypoints[WAYPOINT_COUNT - 1];
        let pit_mid = Waypoint::new((wp_last.x + wp0.x) / 2, (wp_last.y + wp0.y) / 2);
        let pit_angle = atan2_u8(wp0.y - wp_last.y, wp0.x - wp_last.x);
        stamp_feature_patch(&mut tiles, pit_mid, pit_angle, 2, 1, TileKind::PitZone);

        // Stamp circuit-specific Dash-Plates, Jump-Plates, Ice, and Rough strips.
        match id {
            TrackId::NeonCity => {
                stamp_waypoint_feature(&mut tiles, &waypoints, 2, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 6, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 10, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 13, 1, TileKind::JumpPlate);
            }
            TrackId::CobaltOcean => {
                stamp_waypoint_feature(&mut tiles, &waypoints, 2, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 4, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 7, 1, TileKind::JumpPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 9, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 12, 1, TileKind::JumpPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 14, 1, TileKind::DashPlate);
            }
            TrackId::SandstormCanyon => {
                stamp_waypoint_feature(&mut tiles, &waypoints, 2, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 5, 1, TileKind::Rough);
                stamp_waypoint_feature(&mut tiles, &waypoints, 8, 1, TileKind::JumpPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 10, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 13, 1, TileKind::Rough);
            }
            TrackId::MagmaCore => {
                stamp_waypoint_feature(&mut tiles, &waypoints, 2, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 4, 1, TileKind::Ice);
                stamp_waypoint_feature(&mut tiles, &waypoints, 6, 1, TileKind::JumpPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 8, 1, TileKind::Rough);
                stamp_waypoint_feature(&mut tiles, &waypoints, 10, 1, TileKind::DashPlate);
                stamp_waypoint_feature(&mut tiles, &waypoints, 12, 1, TileKind::Ice);
                stamp_waypoint_feature(&mut tiles, &waypoints, 14, 1, TileKind::JumpPlate);
            }
        }

        // Compute overhead start/finish gantry posts flanking the finish line.
        let perp_angle = start_angle.wrapping_add(64);
        let px = crate::math::cos_q10(perp_angle);
        let py = crate::math::sin_q10(perp_angle);
        let span = (half_width + 1) * TILE_PIXELS;
        let finish_gantry = FinishGantry {
            left_x: finish_center.x - ((px * span) >> 10),
            left_y: finish_center.y - ((py * span) >> 10),
            right_x: finish_center.x + ((px * span) >> 10),
            right_y: finish_center.y + ((py * span) >> 10),
        };

        // Place cyber-pylons outside the track around alternating waypoints.
        let mut pylons = [None; MAX_PYLONS];
        let mut pylon_count = 0usize;
        for i in 0..WAYPOINT_COUNT {
            if pylon_count >= MAX_PYLONS {
                break;
            }
            let a = waypoints[i];
            let b = waypoints[(i + 1) % WAYPOINT_COUNT];
            let ang = atan2_u8(b.y - a.y, b.x - a.x).wrapping_add(64);
            let side = if i % 2 == 0 { 1 } else { -1 };
            let dist = (half_width + 3) * TILE_PIXELS;
            let cand_x = (a.x + side * ((crate::math::cos_q10(ang) * dist) >> 10))
                .clamp(24, WORLD_TEXELS - 24);
            let cand_y = (a.y + side * ((crate::math::sin_q10(ang) * dist) >> 10))
                .clamp(24, WORLD_TEXELS - 24);
            let col = (cand_x / TILE_PIXELS) as usize;
            let row = (cand_y / TILE_PIXELS) as usize;
            if tiles[row * TRACK_COLS + col] == TileKind::Void {
                pylons[pylon_count] = Some(TrackPylon {
                    x: cand_x,
                    y: cand_y,
                    accent_alt: i % 2 == 1,
                });
                pylon_count += 1;
            }
        }

        Self {
            id,
            tiles,
            waypoints,
            start_angle,
            finish_gantry,
            pylons,
            pylon_count,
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
    pub const fn waypoints(&self) -> &[Waypoint; WAYPOINT_COUNT] {
        &self.waypoints
    }

    #[must_use]
    pub const fn start_angle(&self) -> u8 {
        self.start_angle
    }

    #[must_use]
    pub const fn finish_gantry(&self) -> FinishGantry {
        self.finish_gantry
    }

    #[must_use]
    pub const fn pylons(&self) -> &[Option<TrackPylon>; MAX_PYLONS] {
        &self.pylons
    }

    #[must_use]
    pub const fn pylon_count(&self) -> usize {
        self.pylon_count
    }

    /// Looks up the tile at tile coordinates `(col, row)`.
    #[must_use]
    pub const fn tile_at(&self, col: i32, row: i32) -> TileKind {
        if col < 0 || row < 0 || col >= TRACK_COLS as i32 || row >= TRACK_ROWS as i32 {
            TileKind::Void
        } else {
            self.tiles[(row as usize) * TRACK_COLS + (col as usize)]
        }
    }

    /// Looks up the tile at world texel coordinates `(wx, wy)`.
    #[must_use]
    pub const fn tile_at_texel(&self, wx: i32, wy: i32) -> TileKind {
        self.tile_at(wx >> 4, wy >> 4)
    }

    /// Computes a starting grid position (`x_fp`, `y_fp`, `angle_q8`) for slot `0..8`.
    #[must_use]
    pub fn start_grid_pose(&self, slot: usize) -> (i32, i32, u16) {
        let wp0 = self.waypoints[0];
        let wp_prev = self.waypoints[WAYPOINT_COUNT - 1];
        let ang = self.start_angle;
        let fx = crate::math::cos_q10(ang);
        let fy = crate::math::sin_q10(ang);
        let rx = -fy;
        let ry = fx;

        // Place grid just behind waypoint 0 along the start straight.
        let base_x = (wp0.x * 5 + wp_prev.x) / 6;
        let base_y = (wp0.y * 5 + wp_prev.y) / 6;

        let row = (slot / 2) as i32;
        let lateral = if slot % 2 == 0 { -14 } else { 14 };
        let back = 18 + row * 16;

        let wx = base_x - ((fx * back) >> 10) + ((rx * lateral) >> 10);
        let wy = base_y - ((fy * back) >> 10) + ((ry * lateral) >> 10);
        (wx << POS_SHIFT, wy << POS_SHIFT, (ang as u16) << 8)
    }

    /// Samples the procedural Mode-7 floor color at world texel `(wx, wy)` and frame `tick`.
    #[must_use]
    pub fn sample_texel(&self, wx: i32, wy: i32, tick: u32) -> Color {
        let theme = self.id.theme();
        let tile = self.tile_at_texel(wx, wy);
        let tx = wx & 15;
        let ty = wy & 15;
        let checker = ((wx >> 4) ^ (wy >> 4)) & 1;

        match tile {
            TileKind::Void => {
                // Subtle scrolling cyber-grid / ocean waves / lava glow in the void below.
                let gx = (wx >> 5) & 1;
                let gy = (wy >> 5) & 1;
                let on_grid = (wx & 31) == 0 || (wy & 31) == 0;
                if on_grid && self.id == TrackId::NeonCity {
                    Color::rgb(28, 42, 82)
                } else if (gx ^ gy) == 0 {
                    theme.void_a
                } else {
                    theme.void_b
                }
            }
            TileKind::Guardrail => {
                // Pulsing futuristic energy guardrail!
                let pulse = (((wx + wy) >> 2) + (tick as i32 >> 1)) & 3;
                if pulse == 0 {
                    theme.rail_a
                } else if pulse == 2 {
                    theme.rail_b
                } else {
                    Color::rgb(32, 38, 56)
                }
            }
            TileKind::Road => {
                // Metallic anti-grav track panels with crisp lane markings.
                if tx == 0 || ty == 0 {
                    theme.road_b
                } else if (tx == 7 || tx == 8) && (ty & 4) == 0 {
                    theme.road_stripe
                } else if checker == 0 {
                    theme.road_a
                } else {
                    theme.road_b
                }
            }
            TileKind::Finish => {
                let c = ((tx >> 2) ^ (ty >> 2)) & 1;
                if c == 0 {
                    Color::rgb(246, 250, 255)
                } else {
                    Color::rgb(22, 26, 38)
                }
            }
            TileKind::DashPlate => {
                // Animated neon cyan/yellow boost chevrons!
                let phase = ((ty + (tick as i32 * 2)) & 15) - (tx - 8).abs();
                if (phase & 7) < 3 {
                    Color::rgb(255, 236, 64)
                } else if (phase & 7) < 5 {
                    Color::rgb(42, 244, 255)
                } else {
                    Color::rgb(26, 82, 138)
                }
            }
            TileKind::PitZone => {
                // Neon pink/magenta energy recharge strip!
                let glow = ((tx + ty + tick as i32) & 7) < 4;
                if tx == 0 || tx == 15 {
                    Color::rgb(255, 255, 255)
                } else if glow {
                    Color::rgb(255, 68, 186)
                } else {
                    Color::rgb(168, 28, 128)
                }
            }
            TileKind::JumpPlate => {
                // High-visibility amber/orange launch ramp chevrons!
                let stripe = ((tx + ty) >> 1) & 3;
                if stripe == 0 || stripe == 1 {
                    Color::rgb(255, 168, 28)
                } else if stripe == 2 {
                    Color::rgb(255, 244, 148)
                } else {
                    Color::rgb(122, 46, 18)
                }
            }
            TileKind::Ice => {
                // Glazed shimmering low-traction ice.
                if ((tx + ty) & 7) == 0 {
                    Color::rgb(228, 250, 255)
                } else if checker == 0 {
                    Color::rgb(138, 214, 248)
                } else {
                    Color::rgb(116, 196, 238)
                }
            }
            TileKind::Rough => {
                // Corrugated hazard strip (amber/dark red).
                if ((tx ^ ty) & 2) == 0 {
                    Color::rgb(198, 72, 34)
                } else {
                    Color::rgb(96, 36, 28)
                }
            }
        }
    }
}

fn track_waypoints(id: TrackId) -> [Waypoint; WAYPOINT_COUNT] {
    match id {
        // Wide high-speed oval with fast chicane (Mute City style)
        TrackId::NeonCity => [
            Waypoint::new(220, 820),
            Waypoint::new(500, 820),
            Waypoint::new(770, 820),
            Waypoint::new(860, 720),
            Waypoint::new(860, 520),
            Waypoint::new(760, 390),
            Waypoint::new(620, 390),
            Waypoint::new(540, 250),
            Waypoint::new(400, 170),
            Waypoint::new(220, 180),
            Waypoint::new(140, 280),
            Waypoint::new(150, 440),
            Waypoint::new(260, 520),
            Waypoint::new(180, 640),
            Waypoint::new(140, 740),
            Waypoint::new(170, 810),
        ],
        // Sweeping figure-8-like coastal highway with huge straights (Big Blue style)
        TrackId::CobaltOcean => [
            Waypoint::new(200, 850),
            Waypoint::new(520, 860),
            Waypoint::new(820, 820),
            Waypoint::new(880, 660),
            Waypoint::new(840, 460),
            Waypoint::new(860, 250),
            Waypoint::new(720, 150),
            Waypoint::new(500, 170),
            Waypoint::new(360, 300),
            Waypoint::new(540, 440),
            Waypoint::new(540, 590),
            Waypoint::new(360, 600),
            Waypoint::new(220, 450),
            Waypoint::new(130, 540),
            Waypoint::new(120, 720),
            Waypoint::new(150, 830),
        ],
        // Technical desert canyon with sharp hairpins & narrow bridges (Sand Ocean style)
        TrackId::SandstormCanyon => [
            Waypoint::new(210, 840),
            Waypoint::new(480, 840),
            Waypoint::new(760, 840),
            Waypoint::new(870, 740),
            Waypoint::new(840, 580),
            Waypoint::new(640, 580),
            Waypoint::new(620, 430),
            Waypoint::new(830, 360),
            Waypoint::new(830, 190),
            Waypoint::new(600, 150),
            Waypoint::new(380, 200),
            Waypoint::new(360, 380),
            Waypoint::new(190, 340),
            Waypoint::new(140, 520),
            Waypoint::new(150, 710),
            Waypoint::new(170, 820),
        ],
        // Intense technical volcano circuit with twists & high-speed backstretch (Fire Field style)
        TrackId::MagmaCore => [
            Waypoint::new(220, 840),
            Waypoint::new(520, 850),
            Waypoint::new(800, 800),
            Waypoint::new(870, 640),
            Waypoint::new(720, 520),
            Waypoint::new(850, 370),
            Waypoint::new(790, 190),
            Waypoint::new(580, 160),
            Waypoint::new(470, 320),
            Waypoint::new(320, 180),
            Waypoint::new(160, 240),
            Waypoint::new(160, 430),
            Waypoint::new(320, 520),
            Waypoint::new(160, 640),
            Waypoint::new(150, 770),
            Waypoint::new(180, 830),
        ],
    }
}

fn paint_road_segment(
    tiles: &mut [TileKind; TRACK_COLS * TRACK_ROWS],
    a: Waypoint,
    b: Waypoint,
    half_width: i32,
) {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let dist = isqrt_u32((dx * dx + dy * dy) as u32).max(1) as i32;
    let steps = (dist / 6).max(4);
    let r2 = half_width * half_width + half_width;
    for s in 0..=steps {
        let wx = a.x + (dx * s) / steps;
        let wy = a.y + (dy * s) / steps;
        let cx = wx / TILE_PIXELS;
        let cy = wy / TILE_PIXELS;
        for oy in -half_width..=half_width {
            for ox in -half_width..=half_width {
                if ox * ox + oy * oy <= r2 {
                    let col = cx + ox;
                    let row = cy + oy;
                    if col >= 2
                        && row >= 2
                        && col < (TRACK_COLS as i32 - 2)
                        && row < (TRACK_ROWS as i32 - 2)
                    {
                        tiles[(row as usize) * TRACK_COLS + (col as usize)] = TileKind::Road;
                    }
                }
            }
        }
    }
}

fn stamp_band(
    tiles: &mut [TileKind; TRACK_COLS * TRACK_ROWS],
    center: Waypoint,
    angle: u8,
    half_width: i32,
    kind: TileKind,
) {
    let perp = angle.wrapping_add(64);
    let px = crate::math::cos_q10(perp);
    let py = crate::math::sin_q10(perp);
    let steps = (half_width + 1) * 4;
    for i in -steps..=steps {
        let wx = center.x + ((px * i * 4) >> 10);
        let wy = center.y + ((py * i * 4) >> 10);
        let col = wx / TILE_PIXELS;
        let row = wy / TILE_PIXELS;
        if col >= 1 && row >= 1 && col < TRACK_COLS as i32 - 1 && row < TRACK_ROWS as i32 - 1 {
            let idx = (row as usize) * TRACK_COLS + (col as usize);
            if tiles[idx].is_track() {
                tiles[idx] = kind;
            }
        }
    }
}

fn stamp_feature_patch(
    tiles: &mut [TileKind; TRACK_COLS * TRACK_ROWS],
    center: Waypoint,
    angle: u8,
    length_tiles: i32,
    width_tiles: i32,
    kind: TileKind,
) {
    let fx = crate::math::cos_q10(angle);
    let fy = crate::math::sin_q10(angle);
    let rx = -fy;
    let ry = fx;
    for along in -length_tiles..=length_tiles {
        for across in -width_tiles..=width_tiles {
            let wx = center.x + ((fx * along * 12) >> 10) + ((rx * across * 12) >> 10);
            let wy = center.y + ((fy * along * 12) >> 10) + ((ry * across * 12) >> 10);
            let col = wx / TILE_PIXELS;
            let row = wy / TILE_PIXELS;
            if col >= 1 && row >= 1 && col < TRACK_COLS as i32 - 1 && row < TRACK_ROWS as i32 - 1 {
                let idx = (row as usize) * TRACK_COLS + (col as usize);
                if tiles[idx] == TileKind::Road {
                    tiles[idx] = kind;
                }
            }
        }
    }
}

fn stamp_waypoint_feature(
    tiles: &mut [TileKind; TRACK_COLS * TRACK_ROWS],
    waypoints: &[Waypoint; WAYPOINT_COUNT],
    wp_index: usize,
    radius: i32,
    kind: TileKind,
) {
    let a = waypoints[wp_index % WAYPOINT_COUNT];
    let b = waypoints[(wp_index + 1) % WAYPOINT_COUNT];
    let mid = Waypoint::new((a.x + b.x) / 2, (a.y + b.y) / 2);
    let ang = atan2_u8(b.y - a.y, b.x - a.x);
    stamp_feature_patch(tiles, mid, ang, radius, radius, kind);
}
