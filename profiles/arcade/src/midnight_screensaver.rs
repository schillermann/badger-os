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

/// Parapet gorilla peek timeline at 20 FPS (7.4 s total):
/// rise behind balustrade (1.6 s), peek over rail up to nose (4.2 s), duck back down (1.6 s).
const PARAPET_RISE_END: u16 = 32;
const PARAPET_HOLD_END: u16 = 116;
const PARAPET_GORILLA_TOTAL_FRAMES: u16 = 148;
const PARAPET_PEEK_MAX_RISE: i32 = 32;

/// Active gorilla cameo hidden behind the rooftop terrace, peeking its face over the back
/// balustrade (`y = 96`) up to its nose while gripping the stone rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParapetGorilla {
    age: u16,
    x: i32,
}

impl ParapetGorilla {
    const fn start(x: i32) -> Self {
        Self { age: 0, x }
    }

    /// Horizontal center coordinate `x` along the open center stretch of the back balustrade.
    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        self.x
    }

    /// Vertical rise (`0..=10` px) of the gorilla's head above the back balustrade (`y = 96`).
    #[must_use]
    pub(crate) const fn rise(self) -> i32 {
        if self.age < PARAPET_RISE_END {
            ((self.age as i32) * PARAPET_PEEK_MAX_RISE) / (PARAPET_RISE_END as i32)
        } else if self.age < PARAPET_HOLD_END {
            PARAPET_PEEK_MAX_RISE
        } else {
            let dt = (self.age - PARAPET_HOLD_END) as i32;
            let span = (PARAPET_GORILLA_TOTAL_FRAMES - PARAPET_HOLD_END) as i32;
            PARAPET_PEEK_MAX_RISE - (dt * PARAPET_PEEK_MAX_RISE) / span
        }
    }

    /// Advances the balustrade peek by one frame; returns `None` once the gorilla ducks back down.
    const fn advance(self) -> Option<Self> {
        let next_age = self.age + 1;
        if next_age >= PARAPET_GORILLA_TOTAL_FRAMES {
            None
        } else {
            Some(Self {
                age: next_age,
                ..self
            })
        }
    }
}

/// Skyscraper gorilla climb-and-peek timeline at 20 FPS (9.0 s total):
/// climb up (2.4 s), rise behind roof (0.9 s), peek up to nose (2.8 s), duck (0.9 s), climb down (2.0 s).
const SKYSCRAPER_CLIMB_UP_END: u16 = 48;
const SKYSCRAPER_PEEK_RISE_END: u16 = 66;
const SKYSCRAPER_PEEK_HOLD_END: u16 = 122;
const SKYSCRAPER_PEEK_DUCK_END: u16 = 140;
const SKYSCRAPER_GORILLA_TOTAL_FRAMES: u16 = 180;
const SKYSCRAPER_PEEK_MAX_RISE: i32 = 18;

/// Current animation stage of the gorilla climbing & peeking behind the Manhattan skyscraper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SkyscraperGorillaPose {
    /// Climbing hand-over-hand up or down the skyscraper wall (`y` in `48..=88`).
    Climbing { y: i32 },
    /// Peeking vertically from behind the skyscraper roof up to its nose (`rise` in `0..=8` px).
    Peeking { rise: i32 },
}

/// Active gorilla cameo climbing a Manhattan skyscraper and peeking from behind it up to its nose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SkyscraperGorilla {
    age: u16,
}

impl SkyscraperGorilla {
    const fn start() -> Self {
        Self { age: 0 }
    }

    /// Current climb/peek pose and vertical coordinate/rise amount.
    #[must_use]
    pub(crate) const fn pose(self) -> SkyscraperGorillaPose {
        if self.age < SKYSCRAPER_CLIMB_UP_END {
            let y = 88 - ((self.age as i32) * 40) / (SKYSCRAPER_CLIMB_UP_END as i32);
            SkyscraperGorillaPose::Climbing { y }
        } else if self.age < SKYSCRAPER_PEEK_RISE_END {
            let dt = (self.age - SKYSCRAPER_CLIMB_UP_END) as i32;
            let span = (SKYSCRAPER_PEEK_RISE_END - SKYSCRAPER_CLIMB_UP_END) as i32;
            SkyscraperGorillaPose::Peeking {
                rise: (dt * SKYSCRAPER_PEEK_MAX_RISE) / span,
            }
        } else if self.age < SKYSCRAPER_PEEK_HOLD_END {
            SkyscraperGorillaPose::Peeking {
                rise: SKYSCRAPER_PEEK_MAX_RISE,
            }
        } else if self.age < SKYSCRAPER_PEEK_DUCK_END {
            let dt = (self.age - SKYSCRAPER_PEEK_HOLD_END) as i32;
            let span = (SKYSCRAPER_PEEK_DUCK_END - SKYSCRAPER_PEEK_HOLD_END) as i32;
            SkyscraperGorillaPose::Peeking {
                rise: SKYSCRAPER_PEEK_MAX_RISE - (dt * SKYSCRAPER_PEEK_MAX_RISE) / span,
            }
        } else {
            let dt = (self.age - SKYSCRAPER_PEEK_DUCK_END) as i32;
            let span = (SKYSCRAPER_GORILLA_TOTAL_FRAMES - SKYSCRAPER_PEEK_DUCK_END) as i32;
            let y = 48 + (dt * 40) / span;
            SkyscraperGorillaPose::Climbing { y }
        }
    }

    /// Advances the skyscraper cameo by one frame; returns `None` once the gorilla climbs back down.
    const fn advance(self) -> Option<Self> {
        let next_age = self.age + 1;
        if next_age >= SKYSCRAPER_GORILLA_TOTAL_FRAMES {
            None
        } else {
            Some(Self { age: next_age })
        }
    }
}

/// Lifecycle of the occasional gorilla cameo director (alternating parapet peeks & skyscraper climbs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GorillaPhase {
    /// Waiting `u16` frames before the next gorilla cameo begins.
    Absent(u16),
    /// Hidden behind the rooftop terrace, peeking its face up over the back balustrade.
    Parapet(ParapetGorilla),
    /// Currently climbing the Manhattan skyscraper and peeking out behind it up to its nose.
    Skyscraper(SkyscraperGorilla),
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
    next_gorilla_climbs: bool,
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
            // Wait ~5.5 s (110 frames) before the first gorilla cameo begins.
            gorilla: GorillaPhase::Absent(110),
            next_gorilla_climbs: (seed_step & 1) == 1,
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

    /// Active balustrade gorilla cameo, if the gorilla is peeking over the rooftop parapet.
    #[must_use]
    pub(crate) const fn parapet_gorilla(&self) -> Option<ParapetGorilla> {
        match self.gorilla {
            GorillaPhase::Parapet(peek) => Some(peek),
            GorillaPhase::Absent(_) | GorillaPhase::Skyscraper(_) => None,
        }
    }

    /// Active skyscraper gorilla cameo, if the gorilla is currently climbing & peeking behind a tower.
    #[must_use]
    pub(crate) const fn skyscraper_gorilla(&self) -> Option<SkyscraperGorilla> {
        match self.gorilla {
            GorillaPhase::Skyscraper(climb) => Some(climb),
            GorillaPhase::Absent(_) | GorillaPhase::Parapet(_) => None,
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
                let climb = self.next_gorilla_climbs;
                self.next_gorilla_climbs = !climb;
                if climb {
                    self.gorilla = GorillaPhase::Skyscraper(SkyscraperGorilla::start());
                } else {
                    // Pick a clear center spot along the back balustrade between pillars (x=154..=166).
                    let x = self.rng.range_u32(154, 166) as i32;
                    self.gorilla = GorillaPhase::Parapet(ParapetGorilla::start(x));
                }
            }
            GorillaPhase::Absent(wait) => {
                self.gorilla = GorillaPhase::Absent(wait - 1);
            }
            GorillaPhase::Parapet(peek) => {
                self.gorilla = match peek.advance() {
                    Some(next) => GorillaPhase::Parapet(next),
                    // Wait 12–20 seconds (240..=400 frames) before the next gorilla cameo.
                    None => GorillaPhase::Absent(self.rng.range_u32(240, 400) as u16),
                };
            }
            GorillaPhase::Skyscraper(climb) => {
                self.gorilla = match climb.advance() {
                    Some(next) => GorillaPhase::Skyscraper(next),
                    // Wait 12–20 seconds (240..=400 frames) before the next gorilla cameo.
                    None => GorillaPhase::Absent(self.rng.range_u32(240, 400) as u16),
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
    fn gorilla_alternates_parapet_peeks_and_skyscraper_climb_peeks() {
        let mut scene = MidnightScene::seeded(42);
        assert!(
            scene.parapet_gorilla().is_none() && scene.skyscraper_gorilla().is_none(),
            "gorilla should not start mid-visit on frame 0"
        );

        let mut parapet_visits = 0u32;
        let mut climb_visits = 0u32;
        let mut was_parapet = false;
        let mut was_climbing = false;
        let mut saw_parapet_full_peek = false;
        let mut saw_sky_climb = false;
        let mut saw_sky_peek = false;

        for _ in 0..1_200 {
            scene.step();
            if let Some(peek) = scene.parapet_gorilla() {
                if !was_parapet {
                    parapet_visits += 1;
                    was_parapet = true;
                }
                assert!(
                    (154..=166).contains(&peek.x()),
                    "parapet gorilla must peek in the open center balustrade stretch"
                );
                if peek.rise() == PARAPET_PEEK_MAX_RISE {
                    saw_parapet_full_peek = true;
                }
            } else {
                was_parapet = false;
            }

            if let Some(climb) = scene.skyscraper_gorilla() {
                if !was_climbing {
                    climb_visits += 1;
                    was_climbing = true;
                }
                match climb.pose() {
                    SkyscraperGorillaPose::Climbing { .. } => saw_sky_climb = true,
                    SkyscraperGorillaPose::Peeking {
                        rise: SKYSCRAPER_PEEK_MAX_RISE,
                    } => saw_sky_peek = true,
                    SkyscraperGorillaPose::Peeking { .. } => {}
                }
            } else {
                was_climbing = false;
            }
        }

        assert!(
            parapet_visits >= 1,
            "gorilla should peek up over the rooftop parapet (got {parapet_visits})"
        );
        assert!(
            climb_visits >= 1,
            "gorilla should climb and peek behind the skyscraper (got {climb_visits})"
        );
        assert!(
            saw_parapet_full_peek,
            "gorilla must rise behind the rooftop parapet up to its nose"
        );
        assert!(
            saw_sky_climb,
            "gorilla must climb up and down the skyscraper wall"
        );
        assert!(
            saw_sky_peek,
            "gorilla must peek from behind the skyscraper up to its nose"
        );
    }
}
