//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! New York High-Society Midnight Party rooftop screensaver: manages the 20 FPS rooftop animation
//! timeline, occasional distant emergency vehicles passing far below on Manhattan avenues
//! (Fire Truck, Ambulance, Police), and live stereo midnight jazz + siren audio.

use badger_abi::AudioSource;

use crate::midnight_audio::{
    EmergencyVehicle, MidnightAudioSynth, StreetDirection, MIDNIGHT_PROGRESSION_COUNT,
};
use crate::screensaver::{Rng32, VIRTUAL_WIDTH};

const MIDNIGHT_INITIAL_SEED: u32 = 0x1929_A7C0;

/// Duration of one distant emergency vehicle pass (`80` frames = `4.0 s` at 20 FPS), matching
/// the 4-second stereo siren audio sweep.
const EMERGENCY_PASS_FRAMES: u16 = 80;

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

    /// Advances the rooftop midnight party simulation and distant NYC street director by 1 frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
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
}
