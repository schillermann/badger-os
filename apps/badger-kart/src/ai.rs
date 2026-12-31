//! Zero-heap deterministic waypoint CPU driver object for Badger Kart.

use crate::entity::{ItemKind, Kart, KartInput, MAX_PLAYERS};
use crate::math::{angle_diff_i8, atan2_u8};
use crate::track::{TrackMap, WAYPOINT_COUNT};

/// Immutable waypoint-following CPU driver for a single simulation tick.
#[derive(Clone, Copy)]
pub struct WaypointDriver<'a> {
    karts: &'a [Kart; MAX_PLAYERS],
    track: &'a TrackMap,
    tick: u32,
}

impl<'a> WaypointDriver<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(karts: &'a [Kart; MAX_PLAYERS], track: &'a TrackMap, tick: u32) -> Self {
        Self { karts, track, tick }
    }

    /// Computes one tick of [`KartInput`] for CPU racer `slot`.
    #[must_use]
    pub fn drive(&self, slot: usize) -> KartInput {
        let me = &self.karts[slot];
        let wp_idx = usize::from(me.next_waypoint()) % WAYPOINT_COUNT;
        let wp = self.track.waypoints()[wp_idx];

        let lane_offset = ((slot as i32) - 1) * 10;
        let tx = wp.x
            + if wp_idx % 2 == 0 {
                lane_offset
            } else {
                -lane_offset
            };
        let ty = wp.y
            + if wp_idx % 2 == 1 {
                lane_offset
            } else {
                -lane_offset
            };

        let desired = atan2_u8(ty - me.y_texel(), tx - me.x_texel());
        let diff = angle_diff_i8(desired, me.angle_u8());

        let steer: i8 = if diff > 5 {
            1
        } else if diff < -5 {
            -1
        } else {
            0
        };
        let drift = diff.abs() > 26 && me.speed_q8() > 420;
        let use_item = self.should_fire_item(slot, me, diff);

        KartInput::new(steer, true, false, drift, use_item)
    }

    fn should_fire_item(&self, slot: usize, me: &Kart, diff: i32) -> bool {
        match me.held_item() {
            ItemKind::None => false,
            ItemKind::TurboBerry => {
                diff.abs() < 12 && (self.tick.wrapping_add(slot as u32 * 7) % 15) == 0
            }
            ItemKind::Banana => (self.tick.wrapping_add(slot as u32 * 13) % 45) == 0,
            ItemKind::BadgerShell => self.rival_ahead(slot, me),
        }
    }

    fn rival_ahead(&self, slot: usize, me: &Kart) -> bool {
        for (other_idx, other) in self.karts.iter().enumerate() {
            if other_idx == slot {
                continue;
            }
            let dx = other.x_texel() - me.x_texel();
            let dy = other.y_texel() - me.y_texel();
            if dx * dx + dy * dy < 220 * 220 {
                let ang = atan2_u8(dy, dx);
                if angle_diff_i8(ang, me.angle_u8()).abs() < 14 {
                    return true;
                }
            }
        }
        false
    }
}
