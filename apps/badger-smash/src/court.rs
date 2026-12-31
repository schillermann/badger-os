//! Fixed-point 8.8 court geometry and goal-zone definitions for **Badger Smash**
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float).

/// Logical media surface width in pixels.
pub const SURFACE_WIDTH: u32 = 320;
/// Logical media surface height in pixels.
pub const SURFACE_HEIGHT: u32 = 200;

/// Bit shift for signed 8.8 fixed-point coordinates and velocities.
pub const FP_SHIFT: i32 = 8;
/// One pixel in 8.8 fixed-point units (`256`).
pub const FP_ONE: i32 = 1 << FP_SHIFT;

/// Left inner boundary of the playable court (goal wall lies to the left).
pub const COURT_LEFT: i32 = 12;
/// Right inner boundary of the playable court (goal wall lies to the right).
pub const COURT_RIGHT: i32 = 308;
/// Top inner boundary of the playable court (neon bounce rail lies above).
pub const COURT_TOP: i32 = 10;
/// Bottom inner boundary of the playable court (neon bounce rail lies below).
pub const COURT_BOTTOM: i32 = 190;
/// Horizontal center net X coordinate.
pub const NET_X: i32 = 160;
/// Vertical court center Y coordinate.
pub const COURT_CENTER_Y: i32 = 100;

/// Top Y pixel of the central 5-point bullseye goal zone.
pub const FIVE_PT_TOP: i32 = 72;
/// Bottom Y pixel (exclusive) of the central 5-point bullseye goal zone.
pub const FIVE_PT_BOTTOM: i32 = 128;

/// Collision radius of each Badger athlete in pixels.
pub const PLAYER_RADIUS_PX: i32 = 9;
/// Collision radius of the flying energy disc in pixels.
pub const DISC_RADIUS_PX: i32 = 5;

/// Minimum X position (pixels) for Player 1 (left half-court).
pub const P1_MIN_X: i32 = COURT_LEFT + 14;
/// Maximum X position (pixels) for Player 1 (left half-court).
pub const P1_MAX_X: i32 = NET_X - 16;
/// Minimum X position (pixels) for Player 2 / CPU (right half-court).
pub const P2_MIN_X: i32 = NET_X + 16;
/// Maximum X position (pixels) for Player 2 / CPU (right half-court).
pub const P2_MAX_X: i32 = COURT_RIGHT - 14;

/// Minimum Y position (pixels) for either player inside the rails.
pub const PLAYER_MIN_Y: i32 = COURT_TOP + 12;
/// Maximum Y position (pixels) for either player inside the rails.
pub const PLAYER_MAX_Y: i32 = COURT_BOTTOM - 12;

/// Starting serve X position (pixels) for Player 1.
pub const P1_SPAWN_X: i32 = 64;
/// Starting serve X position (pixels) for Player 2 / CPU.
pub const P2_SPAWN_X: i32 = 256;

/// Converts an integer pixel coordinate to signed 8.8 fixed-point.
#[must_use]
#[inline]
pub const fn px_to_fp(px: i32) -> i32 {
    px << FP_SHIFT
}

/// Converts a signed 8.8 fixed-point coordinate to integer pixels (arithmetic right shift).
#[must_use]
#[inline]
pub const fn fp_to_px(fp: i32) -> i32 {
    fp >> FP_SHIFT
}

/// Scoring zone struck along either side's goal wall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CourtZone {
    /// Outer yellow goal zone worth 3 points.
    ThreePoint,
    /// Center crimson/gold bullseye goal zone worth 5 points.
    FivePoint,
}

impl CourtZone {
    /// Point value awarded for scoring in this zone.
    #[must_use]
    pub const fn points(self) -> u8 {
        match self {
            Self::ThreePoint => 3,
            Self::FivePoint => 5,
        }
    }
}

/// Classifies a goal impact at vertical pixel coordinate `y_px` into its [`CourtZone`].
#[must_use]
pub const fn goal_zone_for_y(y_px: i32) -> CourtZone {
    if y_px >= FIVE_PT_TOP && y_px < FIVE_PT_BOTTOM {
        CourtZone::FivePoint
    } else {
        CourtZone::ThreePoint
    }
}

/// Clamps an 8.8 fixed-point player coordinate `(x_fp, y_fp)` to the legal half-court for `player` (`0` = P1, `1` = P2).
#[must_use]
pub const fn clamp_player_fp(player: u8, x_fp: i32, y_fp: i32) -> (i32, i32) {
    let (min_x, max_x) = if player == 0 {
        (px_to_fp(P1_MIN_X), px_to_fp(P1_MAX_X))
    } else {
        (px_to_fp(P2_MIN_X), px_to_fp(P2_MAX_X))
    };
    let min_y = px_to_fp(PLAYER_MIN_Y);
    let max_y = px_to_fp(PLAYER_MAX_Y);

    let cx = if x_fp < min_x {
        min_x
    } else if x_fp > max_x {
        max_x
    } else {
        x_fp
    };
    let cy = if y_fp < min_y {
        min_y
    } else if y_fp > max_y {
        max_y
    } else {
        y_fp
    };
    (cx, cy)
}
