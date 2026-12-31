//! Zero-heap deterministic waypoint CPU driver object for Badger Kart.

use crate::entity::{
    Hazard, HazardKind, ItemKind, Kart, KartInput, RacePace, MAX_HAZARDS, MAX_PLAYERS,
    SUPER_JUMP_CLEAR_Z, TOTAL_LAPS,
};
use crate::math::{angle_diff_i8, atan2_u8, cos_q10, sin_q10, TRIG_SHIFT};
use crate::track::{TrackMap, WAYPOINT_COUNT};

/// Immutable per-slot CPU driving personality (racing line, base pace, corner drift angle).
#[derive(Clone, Copy)]
struct CpuProfile {
    lane_offset: i32,
    base_pace_pct: i32,
    drift_threshold: i32,
}

impl CpuProfile {
    const SLOTS: [Self; MAX_PLAYERS] = [
        Self {
            lane_offset: -6,
            base_pace_pct: 100,
            drift_threshold: 26,
        },
        Self {
            lane_offset: 6,
            base_pace_pct: 102,
            drift_threshold: 24,
        },
        Self {
            lane_offset: -10,
            base_pace_pct: 100,
            drift_threshold: 28,
        },
        Self {
            lane_offset: 12,
            base_pace_pct: 98,
            drift_threshold: 22,
        },
    ];

    const fn for_slot(slot: usize) -> Self {
        Self::SLOTS[slot % MAX_PLAYERS]
    }
}

/// Immutable waypoint-following CPU driver for a single simulation tick.
#[derive(Clone, Copy)]
pub struct WaypointDriver<'a> {
    karts: &'a [Kart; MAX_PLAYERS],
    hazards: &'a [Option<Hazard>; MAX_HAZARDS],
    track: &'a TrackMap,
    tick: u32,
}

impl<'a> WaypointDriver<'a> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        karts: &'a [Kart; MAX_PLAYERS],
        hazards: &'a [Option<Hazard>; MAX_HAZARDS],
        track: &'a TrackMap,
        tick: u32,
    ) -> Self {
        Self {
            karts,
            hazards,
            track,
            tick,
        }
    }

    /// Computes one tick of [`KartInput`] for CPU racer `slot`.
    #[must_use]
    pub fn drive(&self, slot: usize) -> KartInput {
        let me = &self.karts[slot];
        let profile = CpuProfile::for_slot(slot);
        let wp_idx = usize::from(me.next_waypoint()) % WAYPOINT_COUNT;
        let wp = self.track.waypoints()[wp_idx];

        let lane_offset = profile.lane_offset;
        let wp_tx = wp.x
            + if wp_idx % 2 == 0 {
                lane_offset
            } else {
                -lane_offset
            };
        let wp_ty = wp.y
            + if wp_idx % 2 == 1 {
                lane_offset
            } else {
                -lane_offset
            };

        let wp_desired = atan2_u8(wp_ty - me.y_texel(), wp_tx - me.x_texel());
        let wp_diff = angle_diff_i8(wp_desired, me.angle_u8());

        let (steer_diff, evading) = if let Some((ox, oy)) = self.evasion_target(slot, me) {
            let evade_desired = atan2_u8(oy - me.y_texel(), ox - me.x_texel());
            (angle_diff_i8(evade_desired, me.angle_u8()), true)
        } else {
            (wp_diff, false)
        };

        let steer: i8 = if steer_diff > 5 {
            1
        } else if steer_diff < -5 {
            -1
        } else {
            0
        };
        // Never trigger an unintended drift from an overtaking/avoidance lane change.
        let drift = !evading && wp_diff.abs() > profile.drift_threshold && me.speed_q8() > 420;
        let use_item = self.should_fire_item(slot, me, wp_diff);

        KartInput::new(steer, true, false, drift, use_item)
    }

    /// Returns a bounded CPU [`RacePace`] (`94..=109%`) combining per-slot personality with
    /// subtle, fair rubberbanding relative to the leading human racer.
    #[must_use]
    pub fn pace(&self, slot: usize) -> RacePace {
        let me = &self.karts[slot];
        let profile = CpuProfile::for_slot(slot);
        let my_progress = me.race_progress(self.track);

        let ref_progress = self
            .karts
            .iter()
            .filter(|k| k.controller().is_human())
            .map(|k| k.race_progress(self.track))
            .max()
            .unwrap_or_else(|| {
                self.karts
                    .iter()
                    .map(|k| k.race_progress(self.track))
                    .max()
                    .unwrap_or(my_progress)
            });

        let delta_wp = (ref_progress - my_progress) / 100_000;
        let mut rubberband = if delta_wp > 0 {
            (delta_wp * 2).min(8)
        } else if delta_wp < 0 {
            -((-delta_wp) * 2).min(5)
        } else {
            0
        };

        let final_stretch =
            me.lap() >= TOTAL_LAPS && usize::from(me.next_waypoint()) >= WAYPOINT_COUNT / 2;
        if final_stretch && rubberband > 3 {
            rubberband = 3;
        }

        RacePace::clamped((profile.base_pace_pct + rubberband).clamp(94, 109))
    }

    /// Returns a smooth long-lookahead lateral pass point `(tx, ty)` when another kart or a
    /// dropped banana blocks the road ahead, verifying both midpoint and target stay on-road.
    fn evasion_target(&self, slot: usize, me: &Kart) -> Option<(i32, i32)> {
        let mut closest_fwd = i32::MAX;
        let mut blocker_lat = 0i32;

        let mut check_blocker = |tx: i32, ty: i32, max_lat: i32| {
            let (fwd, lat) = me.local_offset_to(tx, ty);
            if (8..=48).contains(&fwd) && lat.abs() < max_lat && fwd < closest_fwd {
                closest_fwd = fwd;
                blocker_lat = lat;
            }
        };

        for (other_idx, other) in self.karts.iter().enumerate() {
            if other_idx != slot && !other.is_ghost() && other.hop_z() < SUPER_JUMP_CLEAR_Z {
                check_blocker(other.x_texel(), other.y_texel(), 15);
            }
        }
        for hazard in self.hazards.iter().flatten() {
            if hazard.kind() == HazardKind::Banana {
                check_blocker(hazard.x_texel(), hazard.y_texel(), 14);
            }
        }

        if closest_fwd == i32::MAX {
            return None;
        }

        let cos_a = cos_q10(me.angle_u8());
        let sin_a = sin_q10(me.angle_u8());
        let side: i32 = if blocker_lat >= 0 { -1 } else { 1 };
        let ahead = closest_fwd.clamp(42, 64);
        for dir in [side, -side] {
            let lat_shift = dir * 18;
            let mid_x =
                me.x_texel() + ((cos_a * (ahead / 2) - sin_a * (lat_shift / 2)) >> TRIG_SHIFT);
            let mid_y =
                me.y_texel() + ((sin_a * (ahead / 2) + cos_a * (lat_shift / 2)) >> TRIG_SHIFT);
            let px = me.x_texel() + ((cos_a * ahead - sin_a * lat_shift) >> TRIG_SHIFT);
            let py = me.y_texel() + ((sin_a * ahead + cos_a * lat_shift) >> TRIG_SHIFT);
            if self.track.tile_at_texel(mid_x, mid_y).is_road()
                && self.track.tile_at_texel(px, py).is_road()
            {
                return Some((px, py));
            }
        }
        None
    }

    fn should_fire_item(&self, slot: usize, me: &Kart, diff: i32) -> bool {
        match me.held_item() {
            ItemKind::None => false,
            ItemKind::TurboBerry => {
                diff.abs() < 12 && self.tick.wrapping_add(slot as u32 * 7).is_multiple_of(15)
            }
            ItemKind::Banana => self.tick.wrapping_add(slot as u32 * 13).is_multiple_of(45),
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
    use crate::entity::{ControllerKind, RaceClass};
    use crate::math::POS_SHIFT;
    use crate::track::TrackId;

    const NO_HAZARDS: [Option<Hazard>; MAX_HAZARDS] = [None; MAX_HAZARDS];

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

        let driver = WaypointDriver::new(&karts, &NO_HAZARDS, &track, 0);
        let cmd = driver.drive(1);
        assert_ne!(
            cmd.steer(),
            0,
            "CPU must steer laterally around a blocking kart directly ahead"
        );
        assert!(
            !cmd.drift(),
            "overtaking lane change must not trigger an unintended drift"
        );
    }

    #[test]
    fn cpu_steers_around_banana_hazard_ahead() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let karts = [
            Kart::on_grid(0, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];

        // Drop a banana 24 texels directly in front of CPU 0 by using a temporary forward kart.
        let mut ahead_kart = karts[0];
        let cos_a = cos_q10(ahead_kart.angle_u8());
        let sin_a = sin_q10(ahead_kart.angle_u8());
        ahead_kart.apply_bump(
            (cos_a * 38) >> (TRIG_SHIFT - POS_SHIFT),
            (sin_a * 38) >> (TRIG_SHIFT - POS_SHIFT),
        );
        let mut hazards = NO_HAZARDS;
        hazards[0] = Some(Hazard::dropped_banana(&ahead_kart));

        let driver = WaypointDriver::new(&karts, &hazards, &track, 0);
        let cmd = driver.drive(0);
        assert_ne!(
            cmd.steer(),
            0,
            "CPU must steer laterally around a banana directly ahead"
        );
        assert!(!cmd.drift());
    }

    #[test]
    fn all_cpus_finish_three_laps_competitively_without_offroad_excursions() {
        for track_id in TrackId::ALL {
            let track = TrackMap::generate(track_id);
            let mut karts = [
                Kart::on_grid(0, ControllerKind::Cpu, &track, 0),
                Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
                Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
                Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
            ];
            let mut next_finish = 1u8;
            let mut offroad = [0u32; MAX_PLAYERS];
            let mut finish_tick = [0u32; MAX_PLAYERS];

            for tick in 0..3000u32 {
                let snapshot = karts;
                for kart in &mut karts {
                    kart.update_drafting(&snapshot);
                }
                let driver = WaypointDriver::new(&karts, &NO_HAZARDS, &track, tick);
                let mut inputs = [KartInput::default(); MAX_PLAYERS];
                let mut paces = [RacePace::STANDARD; MAX_PLAYERS];
                for s in 0..MAX_PLAYERS {
                    inputs[s] = driver.drive(s);
                    paces[s] = driver.pace(s);
                }
                for s in 0..MAX_PLAYERS {
                    let ev = karts[s].step(
                        inputs[s],
                        &track,
                        RaceClass::Cc100,
                        paces[s],
                        &mut next_finish,
                    );
                    if !track
                        .tile_at_texel(karts[s].x_texel(), karts[s].y_texel())
                        .is_road()
                    {
                        offroad[s] += 1;
                    }
                    if ev.finished && finish_tick[s] == 0 {
                        finish_tick[s] = tick;
                    }
                }
                for i in 0..MAX_PLAYERS {
                    let (left, right) = karts.split_at_mut(i + 1);
                    for other in right {
                        left[i].resolve_bump_with(other, &track);
                    }
                }
            }

            let min_finish = finish_tick.iter().copied().min().unwrap_or(0);
            let max_finish = finish_tick.iter().copied().max().unwrap_or(0);
            for s in 0..MAX_PLAYERS {
                assert!(
                    finish_tick[s] > 0,
                    "{track_id:?}: CPU {s} failed to finish 3 laps (lap={}, offroad={})",
                    karts[s].lap(),
                    offroad[s]
                );
                assert!(
                    offroad[s] <= 60,
                    "{track_id:?}: CPU {s} spent too many ticks offroad ({})",
                    offroad[s]
                );
            }
            assert!(
                max_finish - min_finish <= 240,
                "{track_id:?}: CPU finish spread too wide ({finish_tick:?})"
            );
        }
    }

    #[test]
    fn karts_bump_apart_physically_and_slipstream_boosts_top_speed() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];

        // Place kart 1 overlapping kart 0 and verify resolve_bump_with separates them.
        let dx_to_0 = (karts[0].x_texel() - karts[1].x_texel() + 4) << POS_SHIFT;
        let dy_to_0 = (karts[0].y_texel() - karts[1].y_texel()) << POS_SHIFT;
        karts[1].apply_bump(dx_to_0, dy_to_0);
        let before_dx = (karts[1].x_q8() - karts[0].x_q8()).abs();
        let (left, right) = karts.split_at_mut(1);
        assert!(left[0].resolve_bump_with(&mut right[0], &track));
        let after_dx = (karts[1].x_q8() - karts[0].x_q8()).abs();
        assert!(
            after_dx > before_dx,
            "overlapping karts must push apart on bump"
        );

        // Place kart 1 directly 30 texels behind kart 0 and accelerate both to verify drafting.
        let mut draft_karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];
        let cos_a = cos_q10(draft_karts[0].angle_u8());
        let sin_a = sin_q10(draft_karts[0].angle_u8());
        let bx = draft_karts[0].x_texel() - ((cos_a * 30) >> TRIG_SHIFT);
        let by = draft_karts[0].y_texel() - ((sin_a * 30) >> TRIG_SHIFT);
        draft_karts[1].apply_bump(
            (bx - draft_karts[1].x_texel()) << POS_SHIFT,
            (by - draft_karts[1].y_texel()) << POS_SHIFT,
        );
        let mut nf = 1u8;
        let gas = KartInput::new(0, true, false, false, false);
        for _ in 0..45 {
            let snap = draft_karts;
            draft_karts[0].update_drafting(&snap);
            draft_karts[1].update_drafting(&snap);
            draft_karts[0].step(gas, &track, RaceClass::Cc100, RacePace::STANDARD, &mut nf);
            draft_karts[1].step(gas, &track, RaceClass::Cc100, RacePace::STANDARD, &mut nf);
        }
        assert!(
            draft_karts[1].is_drafting(),
            "trailing kart must build slipstream"
        );
        assert!(
            draft_karts[1].speed_q8() > RaceClass::Cc100.max_speed_q8(),
            "active slipstream must raise speed above base class max"
        );
    }

    #[test]
    fn cpu_rubberbanding_stays_bounded_and_fair() {
        let track = TrackMap::generate(TrackId::BadgerCircuit);
        let mut karts = [
            Kart::on_grid(0, ControllerKind::Keyboard, &track, 0),
            Kart::on_grid(1, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(2, ControllerKind::Cpu, &track, 0),
            Kart::on_grid(3, ControllerKind::Cpu, &track, 0),
        ];

        // Advance human player 0 several waypoints ahead of CPU 2.
        let mut nf = 1u8;
        let wp_driver = WaypointDriver::new(&karts, &NO_HAZARDS, &track, 0);
        let baseline_pace = wp_driver.pace(2);
        assert!((94..=109).contains(&baseline_pace.pct()));

        for tick in 0..360u32 {
            let drv = WaypointDriver::new(&karts, &NO_HAZARDS, &track, tick);
            let cmd = drv.drive(0);
            karts[0].step(cmd, &track, RaceClass::Cc100, RacePace::STANDARD, &mut nf);
        }
        let trailing_pace = WaypointDriver::new(&karts, &NO_HAZARDS, &track, 360).pace(2);
        assert!(
            trailing_pace > baseline_pace && trailing_pace.pct() <= 109,
            "trailing CPU must receive bounded catch-up pace, got {:?}",
            trailing_pace
        );
    }
}
