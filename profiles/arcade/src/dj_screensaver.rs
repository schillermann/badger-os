//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Rooftop Festival DJ Party screensaver: DJ performance poses, rotating stage effects
//! (lasers, CO2 cryo jets, confetti bursts, sky searchlights), and live multi-track party audio.

use badger_abi::AudioSource;

use crate::dj_audio::{DjAudioSynth, StageFxKind, DJ_TRACK_COUNT};
use crate::screensaver::Rng32;
use crate::screensaver_audio::StereoPan;

const DJ_INITIAL_SEED: u32 = 0x50A7_D15C;

/// Active rooftop festival stage visual effect cycling behind and around the DJ booth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StageEffect {
    /// Sweeping multi-beam festival lasers fanning down from the overhead stage truss.
    LaserShow { age: u16, max_age: u16, pattern: u8 },
    /// Twin white/cyan CO2 cryo smoke jets blasting upward on both sides of the DJ booth.
    CryoJets { age: u16, max_age: u16 },
    /// Colorful festival confetti burst fluttering down over the dancing crowd.
    ConfettiBurst { age: u16, max_age: u16, seed: u32 },
    /// Rooftop sky searchlights & rhythmic club strobe sweeping over the city skyline.
    SpotlightSweep {
        age: u16,
        max_age: u16,
        color_idx: u8,
    },
}

impl StageEffect {
    /// Advances the active stage effect by one frame; returns `Some((fx_kind, pan))` when a new
    /// dramatic stage effect begins so the DJ audio synth can trigger a matching sound effect.
    fn step(&mut self, rng: &mut Rng32) -> Option<(StageFxKind, StereoPan)> {
        let (age, max_age) = match *self {
            Self::LaserShow { age, max_age, .. }
            | Self::CryoJets { age, max_age }
            | Self::ConfettiBurst { age, max_age, .. }
            | Self::SpotlightSweep { age, max_age, .. } => (age, max_age),
        };

        if age + 1 >= max_age {
            *self = Self::spawn(rng);
            return match *self {
                Self::CryoJets { .. } => Some((StageFxKind::CryoWhoosh, StereoPan::clamped(128))),
                Self::ConfettiBurst { .. } => {
                    Some((StageFxKind::ConfettiPop, StereoPan::clamped(128)))
                }
                Self::LaserShow { pattern, .. } => {
                    let pan = if pattern % 2 == 0 { 96 } else { 160 };
                    Some((StageFxKind::PartyHorn, StereoPan::clamped(pan)))
                }
                Self::SpotlightSweep { .. } => None,
            };
        }

        *self = match *self {
            Self::LaserShow {
                age,
                max_age,
                pattern,
            } => Self::LaserShow {
                age: age + 1,
                max_age,
                pattern,
            },
            Self::CryoJets { age, max_age } => Self::CryoJets {
                age: age + 1,
                max_age,
            },
            Self::ConfettiBurst { age, max_age, seed } => Self::ConfettiBurst {
                age: age + 1,
                max_age,
                seed,
            },
            Self::SpotlightSweep {
                age,
                max_age,
                color_idx,
            } => Self::SpotlightSweep {
                age: age + 1,
                max_age,
                color_idx,
            },
        };
        None
    }

    fn spawn(rng: &mut Rng32) -> Self {
        match rng.next_u32() % 4 {
            0 => Self::LaserShow {
                age: 0,
                max_age: rng.range_u32(44, 64) as u16,
                pattern: (rng.next_u32() % 3) as u8,
            },
            1 => Self::CryoJets {
                age: 0,
                max_age: rng.range_u32(34, 48) as u16,
            },
            2 => Self::ConfettiBurst {
                age: 0,
                max_age: rng.range_u32(52, 72) as u16,
                seed: rng.next_u32(),
            },
            _ => Self::SpotlightSweep {
                age: 0,
                max_age: rng.range_u32(44, 62) as u16,
                color_idx: (rng.next_u32() % 5) as u8,
            },
        }
    }
}

/// Animated DJ performance pose behind the turntables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DjPose {
    /// Both hands working the mixer faders and platters.
    Mixing,
    /// Left hand scratching the left vinyl deck, right hand hyping the crowd.
    ScratchLeft,
    /// Right hand scratching the right vinyl deck, left hand on the headphones.
    ScratchRight,
    /// Both arms raised high pumping up the rooftop party crowd.
    HandsUp,
}

/// Hardware-blind, zero-heap Rooftop Festival DJ Party screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DjScene {
    frame: u32,
    rng: Rng32,
    stage_effect: StageEffect,
    audio: DjAudioSynth,
}

impl DjScene {
    /// Code-free primary constructor seeded deterministically from `seed_ms` with an immediate
    /// laser show so the first rendered frames burst with rooftop club atmosphere.
    #[must_use]
    pub(crate) const fn seeded(seed_ms: u64) -> Self {
        Self {
            frame: 0,
            rng: Rng32::new(DJ_INITIAL_SEED ^ (seed_ms as u32)),
            stage_effect: StageEffect::LaserShow {
                age: 0,
                max_age: 48,
                pattern: ((seed_ms / 1_000) % 3) as u8,
            },
            audio: DjAudioSynth::with_track(((seed_ms / 1_000) as usize) % DJ_TRACK_COUNT),
        }
    }

    /// Current animation frame counter (increments at 20 FPS).
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Currently active party song index (`0..DJ_TRACK_COUNT`) driving club lighting themes.
    #[must_use]
    pub(crate) const fn track_index(&self) -> usize {
        self.audio.track_index()
    }

    /// Active rooftop festival stage effect for rendering.
    #[must_use]
    pub(crate) const fn stage_effect(&self) -> StageEffect {
        self.stage_effect
    }

    /// Current DJ performance pose synchronized to the beat and active stage drop.
    #[must_use]
    pub(crate) const fn dj_pose(&self) -> DjPose {
        if matches!(
            self.stage_effect,
            StageEffect::CryoJets { .. } | StageEffect::ConfettiBurst { .. }
        ) && ((self.frame / 8) % 2 == 0)
        {
            return DjPose::HandsUp;
        }
        match (self.frame / 10) % 4 {
            0 => DjPose::Mixing,
            1 => DjPose::ScratchLeft,
            2 => DjPose::HandsUp,
            _ => DjPose::ScratchRight,
        }
    }

    /// Advances the DJ party scene and stage effect director by one animation frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if let Some((fx, pan)) = self.stage_effect.step(&mut self.rng) {
            self.audio.trigger_stage_fx(fx, pan);
        }
    }
}

impl AudioSource for DjScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_through_all_stage_effects_and_dj_poses() {
        let mut scene = DjScene::seeded(42_000);

        let mut saw_lasers = false;
        let mut saw_cryo = false;
        let mut saw_confetti = false;
        let mut saw_spotlights = false;
        let mut saw_hands_up = false;
        let mut saw_scratch = false;

        for _ in 0..800 {
            scene.step();
            match scene.stage_effect() {
                StageEffect::LaserShow { .. } => saw_lasers = true,
                StageEffect::CryoJets { .. } => saw_cryo = true,
                StageEffect::ConfettiBurst { .. } => saw_confetti = true,
                StageEffect::SpotlightSweep { .. } => saw_spotlights = true,
            }
            match scene.dj_pose() {
                DjPose::HandsUp => saw_hands_up = true,
                DjPose::ScratchLeft | DjPose::ScratchRight => saw_scratch = true,
                DjPose::Mixing => {}
            }
        }

        assert!(saw_lasers, "must feature sweeping festival lasers");
        assert!(saw_cryo, "must feature CO2 cryo smoke jets");
        assert!(saw_confetti, "must feature festival confetti bursts");
        assert!(saw_spotlights, "must feature rooftop sky searchlights");
        assert!(saw_hands_up, "DJ must hype the crowd with hands up");
        assert!(saw_scratch, "DJ must scratch the turntables");
    }
}
