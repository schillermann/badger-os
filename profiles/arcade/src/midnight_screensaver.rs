//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! New York High-Society Midnight Party rooftop screensaver: manages the 20 FPS rooftop animation
//! timeline, occasional distant emergency vehicles passing far below on Manhattan avenues
//! (Fire Truck, Ambulance, Police), occasional rooftop gorilla cameos, and live stereo midnight
//! jazz + siren audio.

use badger_abi::AudioSource;

use crate::midnight_audio::{
    EmergencyVehicle, MidnightAudioSynth, StreetDirection, MIDNIGHT_PROGRESSION_COUNT,
};
use crate::screensaver::{Rng32, VIRTUAL_WIDTH};

const MIDNIGHT_INITIAL_SEED: u32 = 0x1929_A7C0;

/// Duration of one distant emergency vehicle pass (`80` frames = `4.0 s` at 20 FPS), matching
/// the 4-second stereo siren audio sweep.
const EMERGENCY_PASS_FRAMES: u16 = 80;

/// Gorilla cameo timeline at 20 FPS: 3.5 s walk-in, 2.0 s center chest-beat, 3.5 s walk-out.
const GORILLA_WALK_IN_FRAMES: u16 = 70;
const GORILLA_BEAT_END_FRAMES: u16 = 110;
const GORILLA_TOTAL_FRAMES: u16 = 180;
const GORILLA_OFFSCREEN_MARGIN: i32 = 26;

/// Horizontal travel direction for a rooftop gorilla cameo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GorillaDirection {
    LeftToRight,
    RightToLeft,
}

impl GorillaDirection {
    /// Unit facing sign (`+1` moving right, `-1` moving left).
    #[must_use]
    pub(crate) const fn sign(self) -> i32 {
        match self {
            Self::LeftToRight => 1,
            Self::RightToLeft => -1,
        }
    }
}

/// Current animation pose of the visiting rooftop gorilla.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GorillaPose {
    /// Knuckle-walking across the foreground terrace.
    Walking,
    /// Paused near center terrace, standing tall and beating its chest.
    ChestBeat,
}

/// Active gorilla cameo strolling across the Manhattan rooftop party.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GorillaVisit {
    age: u16,
    direction: GorillaDirection,
}

impl GorillaVisit {
    const fn start(direction: GorillaDirection) -> Self {
        Self { age: 0, direction }
    }

    /// Travel direction across the rooftop terrace.
    #[must_use]
    pub(crate) const fn direction(self) -> GorillaDirection {
        self.direction
    }

    /// Current pose (`Walking` during entry/exit, `ChestBeat` during the center pause).
    #[must_use]
    pub(crate) const fn pose(self) -> GorillaPose {
        if self.age >= GORILLA_WALK_IN_FRAMES && self.age < GORILLA_BEAT_END_FRAMES {
            GorillaPose::ChestBeat
        } else {
            GorillaPose::Walking
        }
    }

    /// Horizontal center coordinate `x` across the rooftop terrace (`-26..=346`).
    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        let center = (VIRTUAL_WIDTH as i32) / 2;
        let half_span = center + GORILLA_OFFSCREEN_MARGIN;
        let walk_out_frames = (GORILLA_TOTAL_FRAMES - GORILLA_BEAT_END_FRAMES) as i32;
        let ltr_x = if self.age < GORILLA_WALK_IN_FRAMES {
            -GORILLA_OFFSCREEN_MARGIN
                + ((self.age as i32) * half_span) / (GORILLA_WALK_IN_FRAMES as i32)
        } else if self.age < GORILLA_BEAT_END_FRAMES {
            center
        } else {
            let out_age = (self.age - GORILLA_BEAT_END_FRAMES) as i32;
            center + (out_age * half_span) / walk_out_frames
        };
        match self.direction {
            GorillaDirection::LeftToRight => ltr_x,
            GorillaDirection::RightToLeft => (VIRTUAL_WIDTH as i32) - ltr_x,
        }
    }

    /// Advances the cameo by one frame; returns `None` once the gorilla walks off-screen.
    const fn advance(self) -> Option<Self> {
        let next_age = self.age + 1;
        if next_age >= GORILLA_TOTAL_FRAMES {
            None
        } else {
            Some(Self {
                age: next_age,
                ..self
            })
        }
    }
}

/// Lifecycle of the occasional rooftop gorilla cameo director.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GorillaPhase {
    /// Waiting `u16` frames before the gorilla strolls by again.
    Absent(u16),
    /// Currently strolling across the foreground rooftop terrace.
    Strolling(GorillaVisit),
}

/// Active street-level emergency vehicle traveling down the Manhattan canyon far below the roof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EmergencyPass {
    kind: EmergencyVehicle,
    age: u16,
    direction: StreetDirection,
}

impl EmergencyPass {
    const fn start(kind: EmergencyVehicle, direction: StreetDirection) -> Self {
        Self {
            kind,
            age: 0,
            direction,
        }
    }

    /// Emergency vehicle type currently passing below (`FireTruck`, `Ambulance`, or `Police`).
    #[must_use]
    pub(crate) const fn kind(self) -> EmergencyVehicle {
        self.kind
    }

    /// Horizontal street-reflection coordinate `x` in `0..=VIRTUAL_WIDTH` as the vehicle cruises.
    #[must_use]
    pub(crate) const fn street_x(self) -> i32 {
        let span = VIRTUAL_WIDTH as i32;
        let pos = ((self.age as i32) * span) / (EMERGENCY_PASS_FRAMES as i32);
        match self.direction {
            StreetDirection::LeftToRight => pos,
            StreetDirection::RightToLeft => span - pos,
        }
    }

    /// Advances the pass by one frame; returns `None` once the vehicle has passed out of earshot.
    const fn advance(self) -> Option<Self> {
        let next_age = self.age + 1;
        if next_age >= EMERGENCY_PASS_FRAMES {
            None
        } else {
            Some(Self {
                age: next_age,
                ..self
            })
        }
    }
}

/// Lifecycle of the distant Manhattan street-level emergency vehicle director.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmergencyPhase {
    /// Waiting `u16` frames before the next Fire Truck, Ambulance, or Police cruiser passes below.
    Quiet(u16),
    /// Currently passing on the avenue far below with synchronized siren audio & street glow.
    Passing(EmergencyPass),
}

/// Hardware-blind, zero-heap New York High-Society Midnight Party screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MidnightScene {
    frame: u32,
    rng: Rng32,
    emergency: EmergencyPhase,
    next_vehicle: EmergencyVehicle,
    gorilla: GorillaPhase,
    audio: MidnightAudioSynth,
}

impl MidnightScene {
    /// Code-free primary constructor seeded deterministically from `seed_ms`.
    #[must_use]
    pub(crate) const fn seeded(seed_ms: u64) -> Self {
        let seed_step = seed_ms / 1_000;
        Self {
            frame: 0,
            rng: Rng32::new(MIDNIGHT_INITIAL_SEED ^ (seed_ms as u32)),
            // Wait ~1.5 s (30 frames) before the first distant Manhattan siren rolls through.
            emergency: EmergencyPhase::Quiet(30),
            next_vehicle: EmergencyVehicle::from_index(seed_step),
            // Wait ~5.5 s (110 frames) before the first rooftop gorilla cameo strolls by.
            gorilla: GorillaPhase::Absent(110),
            audio: MidnightAudioSynth::with_progression(
                (seed_step as usize) % MIDNIGHT_PROGRESSION_COUNT,
            ),
        }
    }

    /// Current animation frame counter (increments at 20 FPS).
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Active distant street-level emergency vehicle pass, if one is currently driving below.
    #[must_use]
    pub(crate) const fn emergency_pass(&self) -> Option<EmergencyPass> {
        match self.emergency {
            EmergencyPhase::Quiet(_) => None,
            EmergencyPhase::Passing(pass) => Some(pass),
        }
    }

    /// Active rooftop gorilla cameo, if the gorilla is currently strolling past the party.
    #[must_use]
    pub(crate) const fn gorilla_visit(&self) -> Option<GorillaVisit> {
        match self.gorilla {
            GorillaPhase::Absent(_) => None,
            GorillaPhase::Strolling(visit) => Some(visit),
        }
    }

    /// Advances the rooftop midnight party simulation, gorilla cameo, and NYC street director by 1 frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        self.step_emergency();
        self.step_gorilla();
    }

    fn step_emergency(&mut self) {
        match self.emergency {
            EmergencyPhase::Quiet(0) => {
                let kind = self.next_vehicle;
                self.next_vehicle = kind.next();
                let direction = if (self.rng.next_u32() & 1) == 0 {
                    StreetDirection::LeftToRight
                } else {
                    StreetDirection::RightToLeft
                };
                self.emergency = EmergencyPhase::Passing(EmergencyPass::start(kind, direction));
                self.audio.trigger_siren(kind, direction);
            }
            EmergencyPhase::Quiet(wait) => {
                self.emergency = EmergencyPhase::Quiet(wait - 1);
            }
            EmergencyPhase::Passing(pass) => {
                self.emergency = match pass.advance() {
                    Some(next) => EmergencyPhase::Passing(next),
                    // Wait 6–12 seconds (120..=240 frames) before the next distant emergency pass.
                    None => EmergencyPhase::Quiet(self.rng.range_u32(120, 240) as u16),
                };
            }
        }
    }

    fn step_gorilla(&mut self) {
        match self.gorilla {
            GorillaPhase::Absent(0) => {
                let direction = if (self.rng.next_u32() & 1) == 0 {
                    GorillaDirection::LeftToRight
                } else {
                    GorillaDirection::RightToLeft
                };
                self.gorilla = GorillaPhase::Strolling(GorillaVisit::start(direction));
            }
            GorillaPhase::Absent(wait) => {
                self.gorilla = GorillaPhase::Absent(wait - 1);
            }
            GorillaPhase::Strolling(visit) => {
                self.gorilla = match visit.advance() {
                    Some(next) => GorillaPhase::Strolling(next),
                    // Wait 13–22 seconds (260..=440 frames) before the next gorilla strolls by.
                    None => GorillaPhase::Absent(self.rng.range_u32(260, 440) as u16),
                };
            }
        }
    }
}

impl AudioSource for MidnightScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_through_fire_truck_ambulance_and_police_below_with_siren_audio() {
        let mut scene = MidnightScene::seeded(0);
        let mut saw_fire = false;
        let mut saw_ambulance = false;
        let mut saw_police = false;
        let mut saw_siren_audio = false;

        for _ in 0..900 {
            scene.step();
            if let Some(pass) = scene.emergency_pass() {
                match pass.kind() {
                    EmergencyVehicle::FireTruck => saw_fire = true,
                    EmergencyVehicle::Ambulance => saw_ambulance = true,
                    EmergencyVehicle::Police => saw_police = true,
                }
                if scene.audio.has_active_siren() {
                    saw_siren_audio = true;
                }
            }
        }

        assert!(saw_fire, "must occasionally hear/see fire truck below");
        assert!(saw_ambulance, "must occasionally hear/see ambulance below");
        assert!(saw_police, "must occasionally hear/see police below");
        assert!(
            saw_siren_audio,
            "passing emergency vehicle must trigger distant stereo siren audio"
        );
    }

    #[test]
    fn gorilla_occasionally_strolls_by_beats_chest_and_leaves() {
        let mut scene = MidnightScene::seeded(42);
        assert!(
            scene.gorilla_visit().is_none(),
            "gorilla should not start mid-visit on frame 0"
        );

        let mut visits = 0u32;
        let mut was_present = false;
        let mut saw_walking = false;
        let mut saw_chest_beat = false;
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;

        for _ in 0..1_200 {
            scene.step();
            if let Some(visit) = scene.gorilla_visit() {
                if !was_present {
                    visits += 1;
                    was_present = true;
                }
                match visit.pose() {
                    GorillaPose::Walking => saw_walking = true,
                    GorillaPose::ChestBeat => saw_chest_beat = true,
                }
                let x = visit.x();
                if x < min_x {
                    min_x = x;
                }
                if x > max_x {
                    max_x = x;
                }
            } else {
                was_present = false;
            }
        }

        assert!(
            visits >= 2,
            "gorilla should visit repeatedly over 60 seconds (got {visits})"
        );
        assert!(saw_walking, "gorilla must knuckle-walk across the rooftop");
        assert!(
            saw_chest_beat,
            "gorilla must pause in the center to beat its chest"
        );
        assert!(
            min_x < 0 && max_x > VIRTUAL_WIDTH as i32,
            "gorilla must enter and exit cleanly across the full rooftop width ({min_x}..={max_x})"
        );
    }
}
