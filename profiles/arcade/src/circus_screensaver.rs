//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Big-Top Circus screensaver (`Zirkusmanege & begeisterte Zuschauer`):
//! - Rotating live circus ring acts (juggling clown, fearless Circus Badger leaping through a
//!   flaming hoop, unicycle balancing act, and grand finale bow)
//! - Enthusiastic 3-tier grandstand spectators clapping, jumping, performing a La-Ola Mexican
//!   wave, and popping floating cheer icons (`!`, stars, hearts)
//! - Sweeping golden circus spotlights, overhead trapeze swing, fluttering confetti cannons, and
//!   live calliope / brass band / crowd applause stereo audio.

use badger_abi::AudioSource;

use crate::circus_audio::{CircusAudioSynth, CircusFxKind, CIRCUS_SONG_COUNT};
use crate::screensaver::{Rng32, VIRTUAL_WIDTH};
use crate::screensaver_audio::StereoPan;

const CIRCUS_INITIAL_SEED: u32 = 0xB167_0C12;

/// Fixed number of fluttering confetti pieces (zero-heap).
pub(crate) const MAX_CONFETTI: usize = 24;

/// Fixed number of floating spectator cheer bursts above the grandstands (zero-heap).
pub(crate) const MAX_CHEER_BURSTS: usize = 6;

/// Active centerpiece performance inside the circus ring (`Zirkusmanege`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CircusAct {
    /// Cheerful polka-dot clown juggling colorful balls while the Ringmaster presents him.
    JugglingClown { age: u16, max_age: u16 },
    /// Fearless Circus Badger taking a running leap through a blazing ring of fire.
    FlamingHoopLeap { age: u16, max_age: u16 },
    /// Acrobat riding a tall unicycle across the sawdust ring while spinning bright plates.
    UnicycleBalance { age: u16, max_age: u16 },
    /// All circus performers bowing together in the spotlights under a confetti shower.
    GrandFinale { age: u16, max_age: u16 },
}

impl CircusAct {
    const fn next_index(self) -> u8 {
        match self {
            Self::JugglingClown { .. } => 1,
            Self::FlamingHoopLeap { .. } => 2,
            Self::UnicycleBalance { .. } => 3,
            Self::GrandFinale { .. } => 0,
        }
    }

    fn spawn_next(prev: Self, rng: &mut Rng32) -> Self {
        match prev.next_index() {
            0 => Self::JugglingClown {
                age: 0,
                max_age: rng.range_u32(120, 145) as u16,
            },
            1 => Self::FlamingHoopLeap {
                age: 0,
                max_age: rng.range_u32(120, 140) as u16,
            },
            2 => Self::UnicycleBalance {
                age: 0,
                max_age: rng.range_u32(120, 145) as u16,
            },
            _ => Self::GrandFinale {
                age: 0,
                max_age: rng.range_u32(110, 130) as u16,
            },
        }
    }

    /// Advances the current act by one frame and returns any synchronized audio FX & excitement surge.
    fn step(&mut self, rng: &mut Rng32) -> (Option<(CircusFxKind, StereoPan)>, bool) {
        let (age, max_age) = match *self {
            Self::JugglingClown { age, max_age }
            | Self::FlamingHoopLeap { age, max_age }
            | Self::UnicycleBalance { age, max_age }
            | Self::GrandFinale { age, max_age } => (age, max_age),
        };

        if age + 1 >= max_age {
            *self = Self::spawn_next(*self, rng);
            let trigger = match *self {
                Self::GrandFinale { .. } => {
                    Some((CircusFxKind::ConfettiPop, StereoPan::clamped(128)))
                }
                Self::FlamingHoopLeap { .. } => {
                    Some((CircusFxKind::DrumrollCymbal, StereoPan::clamped(128)))
                }
                Self::JugglingClown { .. } => {
                    Some((CircusFxKind::ClownHonk, StereoPan::clamped(152)))
                }
                Self::UnicycleBalance { .. } => {
                    Some((CircusFxKind::CrowdCheer, StereoPan::clamped(128)))
                }
            };
            return (trigger, true);
        }

        let next_age = age + 1;
        let mut fx = None;
        let mut surge = false;

        match *self {
            Self::JugglingClown { max_age, .. } => {
                *self = Self::JugglingClown {
                    age: next_age,
                    max_age,
                };
                if next_age == 48 {
                    fx = Some((CircusFxKind::ClownHonk, StereoPan::clamped(164)));
                    surge = true;
                } else if next_age == 84 {
                    fx = Some((CircusFxKind::CrowdCheer, StereoPan::clamped(128)));
                    surge = true;
                }
            }
            Self::FlamingHoopLeap { max_age, .. } => {
                *self = Self::FlamingHoopLeap {
                    age: next_age,
                    max_age,
                };
                if next_age == 32 || next_age == 86 {
                    fx = Some((CircusFxKind::DrumrollCymbal, StereoPan::clamped(128)));
                } else if next_age == 52 || next_age == 104 {
                    fx = Some((CircusFxKind::CrowdCheer, StereoPan::clamped(128)));
                    surge = true;
                }
            }
            Self::UnicycleBalance { max_age, .. } => {
                *self = Self::UnicycleBalance {
                    age: next_age,
                    max_age,
                };
                if next_age == 60 {
                    fx = Some((CircusFxKind::CrowdCheer, StereoPan::clamped(128)));
                    surge = true;
                }
            }
            Self::GrandFinale { max_age, .. } => {
                *self = Self::GrandFinale {
                    age: next_age,
                    max_age,
                };
                if next_age == 18 || next_age == 64 {
                    fx = Some((CircusFxKind::CrowdCheer, StereoPan::clamped(128)));
                    surge = true;
                } else if next_age == 42 {
                    fx = Some((CircusFxKind::ConfettiPop, StereoPan::clamped(96)));
                    surge = true;
                }
            }
        }

        (fx, surge)
    }
}

/// Visual glyph type for a floating spectator excitement burst above the grandstands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CheerIcon {
    /// Golden sparkle / star burst (`*`).
    Star,
    /// Bright exclamation mark (`!`).
    Exclaim,
    /// Warm crimson cheer heart.
    Heart,
}

/// Floating cheer icon rising enthusiastically above an applauding spectator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CheerBurst {
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) age: u16,
    pub(crate) max_age: u16,
    pub(crate) icon: CheerIcon,
    pub(crate) color_idx: u8,
}

impl CheerBurst {
    const fn dormant(wait: u16) -> Self {
        Self {
            x: 160,
            y: 72,
            age: wait,
            max_age: 0,
            icon: CheerIcon::Star,
            color_idx: 0,
        }
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.max_age > 0 && self.age < self.max_age
    }

    fn step(&mut self, excited: bool, rng: &mut Rng32) {
        if self.max_age == 0 {
            if self.age == 0 {
                self.spawn(rng);
            } else {
                self.age -= 1;
            }
            return;
        }
        if self.age + 1 >= self.max_age {
            let wait = if excited {
                rng.range_u32(4, 14) as u16
            } else {
                rng.range_u32(14, 34) as u16
            };
            *self = Self::dormant(wait);
        } else {
            self.age += 1;
        }
    }

    fn spawn(&mut self, rng: &mut Rng32) {
        // Place across the left and right curved grandstand arcs (avoiding the center curtain).
        let x = if (rng.next_u32() & 1) == 0 {
            rng.range_u32(18, 128) as i16
        } else {
            rng.range_u32(192, 302) as i16
        };
        let y = rng.range_u32(58, 92) as i16;
        let icon = match rng.next_u32() % 3 {
            0 => CheerIcon::Star,
            1 => CheerIcon::Exclaim,
            _ => CheerIcon::Heart,
        };
        *self = Self {
            x,
            y,
            age: 0,
            max_age: rng.range_u32(20, 32) as u16,
            icon,
            color_idx: (rng.next_u32() % 5) as u8,
        };
    }
}

/// One fluttering multi-color circus confetti piece drifting across the big-top tent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ConfettiPiece {
    pub(crate) x_fp: i32,
    pub(crate) y_fp: i32,
    pub(crate) vx_fp: i32,
    pub(crate) vy_fp: i32,
    pub(crate) color_idx: u8,
    pub(crate) active: bool,
}

impl ConfettiPiece {
    const fn inactive() -> Self {
        Self {
            x_fp: 0,
            y_fp: 0,
            vx_fp: 0,
            vy_fp: 0,
            color_idx: 0,
            active: false,
        }
    }

    fn launch(&mut self, from_left: bool, rng: &mut Rng32) {
        let start_x = if from_left {
            rng.range_u32(28, 76) as i32
        } else {
            rng.range_u32(244, 292) as i32
        };
        let start_y = rng.range_u32(34, 78) as i32;
        let vx = if from_left {
            rng.range_u32(60, 260) as i32
        } else {
            -(rng.range_u32(60, 260) as i32)
        };
        let vy = -(rng.range_u32(140, 320) as i32);
        *self = Self {
            x_fp: start_x << 8,
            y_fp: start_y << 8,
            vx_fp: vx,
            vy_fp: vy,
            color_idx: (rng.next_u32() % 6) as u8,
            active: true,
        };
    }

    fn step(&mut self, frame: u32) {
        if !self.active {
            return;
        }
        // Gentle air resistance and flutter sway.
        let flutter = if ((frame + u32::from(self.color_idx)) & 3) < 2 {
            18
        } else {
            -18
        };
        self.x_fp += self.vx_fp + flutter;
        self.y_fp += self.vy_fp;
        self.vx_fp = (self.vx_fp * 15) / 16;
        self.vy_fp = (self.vy_fp + 24).min(240);

        let x = self.x_fp >> 8;
        let y = self.y_fp >> 8;
        if x < -8 || x > (VIRTUAL_WIDTH as i32) + 8 || y > 176 {
            self.active = false;
        }
    }
}

/// Hardware-blind, zero-heap Big-Top Circus screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CircusScene {
    frame: u32,
    rng: Rng32,
    act: CircusAct,
    crowd_excitement: u8,
    wave_active_frames: u16,
    cheers: [CheerBurst; MAX_CHEER_BURSTS],
    confetti: [ConfettiPiece; MAX_CONFETTI],
    audio: CircusAudioSynth,
}

impl CircusScene {
    /// Creates a deterministically seeded Big-Top Circus scene.
    #[must_use]
    pub(crate) fn seeded(seed_ms: u64) -> Self {
        let seed = CIRCUS_INITIAL_SEED ^ (seed_ms as u32);
        let mut rng = Rng32::new(seed);
        let song_idx = ((seed_ms / 1_000) as usize) % CIRCUS_SONG_COUNT;
        let mut scene = Self {
            frame: 0,
            rng,
            act: CircusAct::JugglingClown {
                age: 0,
                max_age: 130,
            },
            crowd_excitement: 72,
            wave_active_frames: 48,
            cheers: [
                CheerBurst::dormant(0),
                CheerBurst::dormant(6),
                CheerBurst::dormant(12),
                CheerBurst::dormant(18),
                CheerBurst::dormant(24),
                CheerBurst::dormant(30),
            ],
            confetti: [ConfettiPiece::inactive(); MAX_CONFETTI],
            audio: CircusAudioSynth::with_song(song_idx),
        };
        // Pre-launch a handful of festive confetti pieces so frame 0 already sparkles.
        for (i, piece) in scene.confetti.iter_mut().enumerate().take(8) {
            piece.launch(i % 2 == 0, &mut rng);
        }
        scene.rng = rng;
        scene
    }

    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    #[must_use]
    pub(crate) const fn act(&self) -> CircusAct {
        self.act
    }

    /// Current spectator enthusiasm level (`0..=100`); high values trigger standing jumps & rapid claps.
    #[must_use]
    pub(crate) const fn crowd_excitement(&self) -> u8 {
        self.crowd_excitement
    }

    /// Returns `true` when the grandstand audience is performing a sweeping La-Ola wave.
    #[must_use]
    pub(crate) const fn is_wave_active(&self) -> bool {
        self.wave_active_frames > 0
    }

    #[must_use]
    pub(crate) const fn cheers(&self) -> &[CheerBurst; MAX_CHEER_BURSTS] {
        &self.cheers
    }

    #[must_use]
    pub(crate) const fn confetti(&self) -> &[ConfettiPiece; MAX_CONFETTI] {
        &self.confetti
    }

    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        let (fx, surge) = self.act.step(&mut self.rng);
        if let Some((kind, pan)) = fx {
            self.audio.trigger_fx(kind, pan);
        }
        if surge {
            self.crowd_excitement = 100;
            self.wave_active_frames = 56;
            self.launch_confetti_burst();
        } else if self.crowd_excitement > 58 && (self.frame % 4 == 0) {
            self.crowd_excitement -= 1;
        }

        if self.wave_active_frames > 0 {
            self.wave_active_frames -= 1;
        } else if self.frame % 110 == 0 {
            // Periodic spontaneous audience La-Ola wave & applause!
            self.wave_active_frames = 48;
            self.crowd_excitement = self.crowd_excitement.max(88);
        }

        let excited = self.crowd_excitement >= 76 || self.wave_active_frames > 0;
        for burst in &mut self.cheers {
            burst.step(excited, &mut self.rng);
        }
        for piece in &mut self.confetti {
            piece.step(self.frame);
        }
    }

    fn launch_confetti_burst(&mut self) {
        let mut spawned = 0usize;
        for (idx, piece) in self.confetti.iter_mut().enumerate() {
            if !piece.active {
                piece.launch(idx % 2 == 0, &mut self.rng);
                spawned += 1;
                if spawned >= 10 {
                    break;
                }
            }
        }
    }
}

impl AudioSource for CircusScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circus_scene_cycles_all_four_ring_acts_and_triggers_crowd_cheers() {
        let mut scene = CircusScene::seeded(42_000);
        let mut saw_clown = false;
        let mut saw_hoop = false;
        let mut saw_unicycle = false;
        let mut saw_finale = false;
        let mut saw_cheer_burst = false;
        let mut saw_wave = false;

        for _ in 0..600 {
            match scene.act() {
                CircusAct::JugglingClown { .. } => saw_clown = true,
                CircusAct::FlamingHoopLeap { .. } => saw_hoop = true,
                CircusAct::UnicycleBalance { .. } => saw_unicycle = true,
                CircusAct::GrandFinale { .. } => saw_finale = true,
            }
            if scene.cheers().iter().any(CheerBurst::is_active) {
                saw_cheer_burst = true;
            }
            if scene.is_wave_active() {
                saw_wave = true;
            }
            scene.step();
        }

        assert!(saw_clown);
        assert!(saw_hoop);
        assert!(saw_unicycle);
        assert!(saw_finale);
        assert!(saw_cheer_burst);
        assert!(saw_wave);
    }
}
