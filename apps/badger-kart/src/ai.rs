//! Zero-heap deterministic waypoint CPU driver object for Badger Kart.

use crate::entity::{ItemKind, Kart, KartInput, MAX_PLAYERS};
use crate::math::{angle_diff_i8, atan2_u8, cos_q10, sin_q10, TRIG_SHIFT};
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
        let mut tx = wp.x
            + if wp_idx % 2 == 0 {
                lane_offset
            } else {
                -lane_offset
            };
        let mut ty = wp.y
            + if wp_idx % 2 == 1 {
                lane_offset
            } else {
                -lane_offset
            };

        if let Some((ox, oy)) = self.overtake_target(slot, me) {
            tx = ox;
            ty = oy;
        }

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

    /// Returns a temporary lateral pass target `(tx, ty)` when another kart blocks the path
    /// directly ahead, preferring the drivable road side with more clearance.
    fn overtake_target(&self, slot: usize, me: &Kart) -> Option<(i32, i32)> {
        let cos_a = cos_q10(me.angle_u8());
        let sin_a = sin_q10(me.angle_u8());
        let mut closest_fwd = i32::MAX;
        let mut blocker_lat = 0i32;

        for (other_idx, other) in self.karts.iter().enumerate() {
            if other_idx == slot {
                continue;
            }
            let dx = other.x_texel() - me.x_texel();
            let dy = other.y_texel() - me.y_texel();
            let fwd = (dx * cos_a + dy * sin_a) >> TRIG_SHIFT;
            if !(6..=52).contains(&fwd) {
                continue;
            }
            let lat = (-dx * sin_a + dy * cos_a) >> TRIG_SHIFT;
            if lat.abs() < 18 && fwd < closest_fwd {
                closest_fwd = fwd;
                blocker_lat = lat;
            }
        }

        if closest_fwd == i32::MAX {
            return None;
        }

        let side: i32 = if blocker_lat >= 0 { -1 } else { 1 };
        let ahead = closest_fwd.min(32);
        for dir in [side, -side] {
            let lat_shift = dir * 26;
            let px = me.x_texel() + ((cos_a * ahead - sin_a * lat_shift) >> TRIG_SHIFT);
            let py = me.y_texel() + ((sin_a * ahead + cos_a * lat_shift) >> TRIG_SHIFT);
            if self.track.tile_at_texel(px, py).is_road() {
                return Some((px, py));
            }
        }
        None
    }

    fn should_fire_item(&self, slot: usize, me: &Kart, diff: i32) -> bool {
        match me.held_item() {
            ItemKind::None => false,
            ItemKind::TurboBerry => {
                diff.abs() < 12 && (self.tick.wrapping_add(slot as u32 * 7) % 15) == 0
            }
            ItemKind::Banana => (self.tick.wrapping_add(slot as u32 * 13) % 45) == 0,
            ItemKind::BadgerShell => self.rival_ahead(slot, me),
            ItemKind::RedShell => {
                self.rival_ahead(slot, me) || (self.tick.wrapping_add(slot as u32 * 5) % 28) == 0
            }
            ItemKind::SuperStar => (self.tick.wrapping_add(slot as u32 * 5) % 12) == 0,
            ItemKind::Lightning => (self.tick.wrapping_add(slot as u32 * 9) % 18) == 0,
            ItemKind::Feather => {
                diff.abs() < 18 && (self.tick.wrapping_add(slot as u32 * 11) % 30) == 0
            }
            ItemKind::Ghost => {
                self.any_rival_holds_item(slot)
                    || (self.tick.wrapping_add(slot as u32 * 17) % 40) == 0
            }
        }
    }

    fn any_rival_holds_item(&self, slot: usize) -> bool {
        self.karts
            .iter()
            .enumerate()
            .any(|(idx, k)| idx != slot && !k.is_ghost() && k.held_item() != ItemKind::None)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entity::ControllerKind;
    use crate::math::POS_SHIFT;
    use crate::track::TrackId;

    #[test]
    fn cpu_steers_laterally_to_overtake_blocking_kart_ahead() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];

        // Place CPU 1 directly 20 texels behind player 0 along the exact same line.
        let cos_a = cos_q10(karts[0].angle_u8());
        let sin_a = sin_q10(karts[0].angle_u8());
        let bx = karts[0].x_texel() - ((cos_a * 20) >> TRIG_SHIFT);
        let by = karts[0].y_texel() - ((sin_a * 20) >> TRIG_SHIFT);
        karts[1].apply_bump(
            (bx - karts[1].x_texel()) << POS_SHIFT,
            (by - karts[1].y_texel()) << POS_SHIFT,
        );

        let driver = WaypointDriver::new(&karts, &track, 0);
        let cmd = driver.drive(1);
        assert_ne!(
            cmd.steer(),
            0,
            "CPU must steer laterally around a blocking kart directly ahead"
        );
    }
}
