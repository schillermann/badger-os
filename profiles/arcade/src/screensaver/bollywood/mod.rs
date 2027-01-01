//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Bollywood Palace Dance screensaver:
//! - Twilight-to-golden-hour Indian palace backdrop featuring a glowing ivory Mughal marble palace
//!   with onion domes, slender minarets, scalloped golden arches, swaying marigold garlands, and a
//!   shimmering reflecting pool with drifting lotus diyas
//! - Synchronized Bollywood dance ensemble in the marble courtyard: a lead couple in crimson/gold
//!   lehenga (with fluttering dupatta scarf) and royal emerald sherwani, flanked by 4 colorful
//!   backing dancers cycling through classic Bollywood & Bhangra choreography formations
//! - Festive Badger mascot cameo in a golden turban joining the dance, drifting marigold & rose
//!   petals, twin brass incense braziers using shared [`RisingPuff`], and stereo Bollywood dhol,
//!   tabla, ghungroo & sitar audio via [`BollywoodAudioSynth`].

mod audio;
mod stage;

use badger_abi::AudioSource;
use badger_compositor::Framebuffer;

use audio::{BollywoodAudioSynth, BollywoodFxKind, BOLLYWOOD_TRACK_COUNT};
use stage::BollywoodStage;

use super::canvas::{PixelCanvas, Wave16, FP_SHIFT, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use super::dsp::StereoPan;
use super::particles::{PuffProfile, RisingPuff, Rng32};
use super::ScreensaverScene;

const BOLLYWOOD_INITIAL_SEED: u32 = 0xB011_4DAD;

/// Number of frames each synchronized Bollywood choreography formation runs (`4.8 s` at 20 FPS).
pub(super) const MOVE_DURATION_FRAMES: u16 = 96;

/// Number of floating lotus diyas drifting gently across the palace reflecting pool.
pub(super) const MAX_FLOATING_DIYAS: usize = 4;

/// Number of fluttering marigold & rose flower petals drifting across the courtyard.
pub(super) const MAX_PETALS: usize = 18;

/// Number of fragrant incense puffs per brass courtyard brazier (shared [`RisingPuff`]).
pub(super) const MAX_INCENSE_PUFFS: usize = 4;

/// Spawn geometry & lifetime profile for courtyard incense smoke puffs.
const INCENSE_PROFILE: PuffProfile = PuffProfile::new(5, 24, 16);

/// Left brass courtyard incense brazier origin `(x, y)`.
pub(super) const LEFT_BRAZIER_ORIGIN: (i32, i32) = (26, 134);

/// Right brass courtyard incense brazier origin `(x, y)`.
pub(super) const RIGHT_BRAZIER_ORIGIN: (i32, i32) = (294, 134);

/// Synchronized Bollywood & Bhangra dance choreography formation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BollywoodMove {
    /// Classic high-energy Bhangra shoulder bounce with raised palms.
    BhangraArms,
    /// Graceful swirling lehenga twirl with billowing golden dupatta scarf.
    LotusTwirl,
    /// Expressive side-to-side Bollywood mudra wave across the marble courtyard.
    DiyaWave,
    /// Festive double-clap spin hop with alternating high kicks.
    ClapSpin,
}

impl BollywoodMove {
    pub(super) const fn next(self) -> Self {
        match self {
            Self::BhangraArms => Self::LotusTwirl,
            Self::LotusTwirl => Self::DiyaWave,
            Self::DiyaWave => Self::ClapSpin,
            Self::ClapSpin => Self::BhangraArms,
        }
    }
}

/// Glowing floating lotus diya drifting serenely across the palace reflecting pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct FloatingDiya {
    x_fp: i32,
    y: i32,
    speed_fp: i32,
    phase: u8,
}

impl FloatingDiya {
    fn spawn(slot: usize, rng: &mut Rng32) -> Self {
        let going_right = (slot & 1) == 0;
        let x = 76 + (slot as i32) * 44 + (rng.next_u32() % 14) as i32;
        let y = 104 + ((slot as i32) % 3) * 4;
        let speed = 26 + (rng.next_u32() % 18) as i32;
        Self {
            x_fp: x << FP_SHIFT,
            y,
            speed_fp: if going_right { speed } else { -speed },
            phase: (rng.next_u32() & 0x0F) as u8,
        }
    }

    fn step(&mut self) {
        self.x_fp += self.speed_fp;
        let x = self.x_fp >> FP_SHIFT;
        if self.speed_fp > 0 && x > 258 {
            self.x_fp = 62 << FP_SHIFT;
        } else if self.speed_fp < 0 && x < 62 {
            self.x_fp = 258 << FP_SHIFT;
        }
    }

    #[must_use]
    pub(super) const fn x(self) -> i32 {
        self.x_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn y(self) -> i32 {
        self.y
    }

    #[must_use]
    pub(super) const fn phase(self) -> u8 {
        self.phase
    }
}

/// Drifting marigold or rose petal fluttering down through the festival air.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MarigoldPetal {
    x_fp: i32,
    y_fp: i32,
    vy_fp: i32,
    sway_phase: u8,
    color_idx: u8,
}

impl MarigoldPetal {
    fn spawn(rng: &mut Rng32, random_y: bool) -> Self {
        let x = rng.range_i32(14, (VIRTUAL_WIDTH as i32) - 14);
        let y = if random_y {
            rng.range_i32(16, (VIRTUAL_HEIGHT as i32) - 12)
        } else {
            rng.range_i32(6, 36)
        };
        Self {
            x_fp: x << FP_SHIFT,
            y_fp: y << FP_SHIFT,
            vy_fp: 96 + (rng.next_u32() % 88) as i32,
            sway_phase: (rng.next_u32() & 0x0F) as u8,
            color_idx: (rng.next_u32() % 4) as u8,
        }
    }

    fn step(&mut self, frame: u32, rng: &mut Rng32) {
        let sway = Wave16::GENTLE.at(((frame / 4) as usize).wrapping_add(self.sway_phase as usize));
        self.x_fp += sway * 24;
        self.y_fp += self.vy_fp;

        let x = self.x_fp >> FP_SHIFT;
        let y = self.y_fp >> FP_SHIFT;
        if y > (VIRTUAL_HEIGHT as i32) - 6 || x < 4 || x > (VIRTUAL_WIDTH as i32) - 4 {
            *self = Self::spawn(rng, false);
        }
    }

    #[must_use]
    pub(super) const fn x(self) -> i32 {
        self.x_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn y(self) -> i32 {
        self.y_fp >> FP_SHIFT
    }

    #[must_use]
    pub(super) const fn color_idx(self) -> u8 {
        self.color_idx
    }
}

/// Periodic celebratory appearance of the Badger mascot in a golden turban on the right pavilion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BadgerCameo {
    /// Waiting off-stage for `wait` frames before stepping out to dance.
    Waiting { wait: u16 },
    /// Dancing joyfully on the right marble terrace for `duration` frames.
    Dancing { ticks: u16, duration: u16 },
}

impl BadgerCameo {
    /// Advances the cameo timer; returns `true` on the exact frame the Badger enters.
    fn step(&mut self, rng: &mut Rng32) -> bool {
        match *self {
            Self::Waiting { wait: 0 } => {
                *self = Self::Dancing {
                    ticks: 0,
                    duration: rng.range_u32(72, 112) as u16,
                };
                true
            }
            Self::Waiting { wait } => {
                *self = Self::Waiting { wait: wait - 1 };
                false
            }
            Self::Dancing { ticks, duration } => {
                let next = ticks + 1;
                if next >= duration {
                    *self = Self::Waiting {
                        wait: rng.range_u32(84, 150) as u16,
                    };
                } else {
                    *self = Self::Dancing {
                        ticks: next,
                        duration,
                    };
                }
                false
            }
        }
    }

    #[must_use]
    pub(super) const fn is_dancing(self) -> bool {
        matches!(self, Self::Dancing { .. })
    }
}

/// Hardware-blind, zero-heap Bollywood Palace Dance screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(super) struct BollywoodScene {
    frame: u32,
    rng: Rng32,
    choreography: BollywoodMove,
    move_ticks: u16,
    diyas: [FloatingDiya; MAX_FLOATING_DIYAS],
    petals: [MarigoldPetal; MAX_PETALS],
    left_incense: [RisingPuff; MAX_INCENSE_PUFFS],
    right_incense: [RisingPuff; MAX_INCENSE_PUFFS],
    badger_cameo: BadgerCameo,
    audio: BollywoodAudioSynth,
}

impl BollywoodScene {
    /// Deterministic constructor seeded from monotonic `seed_ms`.
    #[must_use]
    pub(super) fn seeded(seed_ms: u64) -> Self {
        let seed = BOLLYWOOD_INITIAL_SEED ^ (seed_ms as u32) ^ ((seed_ms >> 32) as u32);
        let mut rng = Rng32::new(seed);

        let diyas = core::array::from_fn(|slot| FloatingDiya::spawn(slot, &mut rng));
        let petals = core::array::from_fn(|_| MarigoldPetal::spawn(&mut rng, true));
        let left_incense = core::array::from_fn(|idx| {
            RisingPuff::spawn_staggered(
                LEFT_BRAZIER_ORIGIN.0,
                LEFT_BRAZIER_ORIGIN.1,
                INCENSE_PROFILE,
                (idx as u16) * 6,
                &mut rng,
            )
        });
        let right_incense = core::array::from_fn(|idx| {
            RisingPuff::spawn_staggered(
                RIGHT_BRAZIER_ORIGIN.0,
                RIGHT_BRAZIER_ORIGIN.1,
                INCENSE_PROFILE,
                (idx as u16) * 6 + 3,
                &mut rng,
            )
        });

        let track = ((seed_ms / 1_000) as usize) % BOLLYWOOD_TRACK_COUNT;
        let audio = BollywoodAudioSynth::with_track(track);

        Self {
            frame: 0,
            rng,
            choreography: BollywoodMove::BhangraArms,
            move_ticks: 0,
            diyas,
            petals,
            left_incense,
            right_incense,
            badger_cameo: BadgerCameo::Waiting { wait: 44 },
            audio,
        }
    }
}

impl ScreensaverScene for BollywoodScene {
    fn frame(&self) -> u32 {
        self.frame
    }

    fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        self.move_ticks += 1;
        if self.move_ticks >= MOVE_DURATION_FRAMES {
            self.move_ticks = 0;
            self.choreography = self.choreography.next();
            let fx = if matches!(
                self.choreography,
                BollywoodMove::LotusTwirl | BollywoodMove::ClapSpin
            ) {
                BollywoodFxKind::GhungrooFlourish
            } else {
                BollywoodFxKind::PetalShower
            };
            self.audio.trigger_fx(fx, StereoPan::clamped(128));
        }

        if self.badger_cameo.step(&mut self.rng) {
            self.audio
                .trigger_fx(BollywoodFxKind::BadgerCameo, StereoPan::from_virtual_x(274));
        }

        for diya in &mut self.diyas {
            diya.step();
        }
        for petal in &mut self.petals {
            petal.step(self.frame, &mut self.rng);
        }
        for puff in &mut self.left_incense {
            puff.step(
                LEFT_BRAZIER_ORIGIN.0,
                LEFT_BRAZIER_ORIGIN.1,
                INCENSE_PROFILE,
                &mut self.rng,
            );
        }
        for puff in &mut self.right_incense {
            puff.step(
                RIGHT_BRAZIER_ORIGIN.0,
                RIGHT_BRAZIER_ORIGIN.1,
                INCENSE_PROFILE,
                &mut self.rng,
            );
        }
    }

    fn mix_audio(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }

    fn draw<F: Framebuffer>(&self, canvas: &mut PixelCanvas<'_, F>) {
        BollywoodStage::new(self).draw(canvas);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_bollywood_choreography_triggers_badger_cameo_and_emits_audible_music() {
        let mut scene = BollywoodScene::seeded(5_432);
        let mut seen_moves = [false; 4];
        let mut saw_badger_dancing = false;

        for _ in 0..420 {
            let idx = match scene.choreography {
                BollywoodMove::BhangraArms => 0,
                BollywoodMove::LotusTwirl => 1,
                BollywoodMove::DiyaWave => 2,
                BollywoodMove::ClapSpin => 3,
            };
            seen_moves[idx] = true;
            if scene.badger_cameo.is_dancing() {
                saw_badger_dancing = true;
            }
            scene.step();
        }

        assert!(
            seen_moves.iter().all(|&hit| hit),
            "Bollywood troupe must cycle through all 4 choreography formations"
        );
        assert!(
            saw_badger_dancing,
            "festive Badger mascot cameo must step out to dance"
        );

        let mut pcm = [[0i16; 2]; 256];
        scene.mix_audio(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_000,
            "Bollywood palace dance synth must be clearly audible (peak={peak})"
        );
    }
}
