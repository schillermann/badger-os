//! Zero-heap waypoint-following CPU auto-pilot for Badger Zero hover-craft (`#![no_std]`).

use crate::entity::{HoverCraft, RacerInput};
use crate::math::{angle_diff_i8, atan2_u8};
use crate::track::{TrackMap, WAYPOINT_COUNT};

/// Stateless CPU pilot computing [`RacerInput`] from the track's waypoint loop.
pub struct AutoPilot;

impl AutoPilot {
    /// Computes driving controls for one CPU hover-craft slot.
    #[must_use]
    pub fn steer(craft: &HoverCraft, track: &TrackMap, tick: u32) -> RacerInput {
        let wp_idx = craft.next_waypoint() as usize;
        let wp = track.waypoints()[wp_idx];
        let next_wp = track.waypoints()[(wp_idx + 1) % WAYPOINT_COUNT];

        // Spread CPU craft across lanes so the pack looks organic and avoids clumping.
        let lane_offset = ((craft.slot() as i32) - 4) * 7;
        let seg_ang = atan2_u8(next_wp.y - wp.y, next_wp.x - wp.x).wrapping_add(64);
        let tx = wp.x + ((crate::math::cos_q10(seg_ang) * lane_offset) >> 10);
        let ty = wp.y + ((crate::math::sin_q10(seg_ang) * lane_offset) >> 10);

        let desired = atan2_u8(ty - craft.y_texels(), tx - craft.x_texels());
        let diff = angle_diff_i8(desired, craft.angle_u8());

        let steer = if diff > 4 {
            1
        } else if diff < -4 {
            -1
        } else {
            0
        };

        // Use L/R air-braking on tight corners!
        let lean_right = diff > 22;
        let lean_left = diff < -22;

        // Trigger Lap-2+ Boost on straights when shield is healthy.
        let straight = diff.abs() <= 10;
        let boost = straight
            && craft.boost_ready()
            && craft.shield() >= 55
            && ((tick + u32::from(craft.slot()) * 17) % 75 == 0);

        RacerInput {
            steer,
            accelerate: diff.abs() < 64,
            brake: diff.abs() >= 72 && craft.speed_fp() > 500,
            lean_left,
            lean_right,
            boost,
            side_attack: false,
        }
    }
}
