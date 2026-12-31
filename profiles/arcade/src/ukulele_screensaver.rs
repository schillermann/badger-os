//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Hawaiian Ukulele Beach screensaver: a cheerful plump man in a floral aloha shirt strumming
//! *"Aloha ʻOe"* at golden tropical sunset, playful dolphins leaping out of the background
//! Pacific lagoon, floating musical notes, rotating island background events (rainbow shimmer,
//! gliding seabirds, glowing tiki sparks, warm ocean breeze), and live 4-string nylon ukulele
//! stereo audio.

use badger_abi::AudioSource;

use crate::screensaver::{Rng32, VIRTUAL_WIDTH};
use crate::screensaver_audio::StereoPan;
use crate::ukulele_audio::{IslandFxKind, UkuleleAudioSynth};

const UKULELE_INITIAL_SEED: u32 = 0xA10F_4BCE;

/// Fixed number of floating musical note particles drifting up from the ukulele (zero-heap).
pub(crate) const MAX_FLOATING_NOTES: usize = 6;

/// Fixed number of leaping dolphin slots in the background Pacific lagoon (zero-heap).
pub(crate) const MAX_DOLPHINS: usize = 2;

/// Active tropical island background event cycling gently across the sunset beach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IslandEvent {
    /// Pastel Hawaiian rainbow shimmering softly over the golden sunset lagoon.
    RainbowShimmer { age: u16, max_age: u16 },
    /// Small V-flock of tropical seabirds gliding across the sunset sky.
    TropicalBirds {
        age: u16,
        max_age: u16,
        from_left: bool,
    },
    /// Warm glowing embers swirling upward from the beachside tiki torch.
    TikiSparks { age: u16, max_age: u16, seed: u32 },
    /// Gentle tropical breeze sending hibiscus petals & extra ocean surf across the beach.
    OceanBreeze { age: u16, max_age: u16 },
}

impl IslandEvent {
    fn step(&mut self, rng: &mut Rng32) -> Option<(IslandFxKind, StereoPan)> {
        let (age, max_age) = match *self {
            Self::RainbowShimmer { age, max_age }
            | Self::TropicalBirds { age, max_age, .. }
            | Self::TikiSparks { age, max_age, .. }
            | Self::OceanBreeze { age, max_age } => (age, max_age),
        };

        if age + 1 >= max_age {
            *self = Self::spawn(*self, rng);
            return match *self {
                Self::TropicalBirds { from_left, .. } => {
                    let pan = if from_left { 84 } else { 172 };
                    Some((IslandFxKind::SeagullCall, StereoPan::clamped(pan)))
                }
                Self::OceanBreeze { .. } => {
                    Some((IslandFxKind::OceanWaveSwell, StereoPan::clamped(128)))
                }
                Self::TikiSparks { .. } => {
                    Some((IslandFxKind::TikiCrackle, StereoPan::clamped(64)))
                }
                Self::RainbowShimmer { .. } => None,
            };
        }

        *self = match *self {
            Self::RainbowShimmer { age, max_age } => Self::RainbowShimmer {
                age: age + 1,
                max_age,
            },
            Self::TropicalBirds {
                age,
                max_age,
                from_left,
            } => Self::TropicalBirds {
                age: age + 1,
                max_age,
                from_left,
            },
            Self::TikiSparks { age, max_age, seed } => Self::TikiSparks {
                age: age + 1,
                max_age,
                seed,
            },
            Self::OceanBreeze { age, max_age } => Self::OceanBreeze {
                age: age + 1,
                max_age,
            },
        };
        None
    }

    const fn kind_index(self) -> u32 {
        match self {
            Self::RainbowShimmer { .. } => 0,
            Self::TropicalBirds { .. } => 1,
            Self::TikiSparks { .. } => 2,
            Self::OceanBreeze { .. } => 3,
        }
    }

    fn spawn(prev: Self, rng: &mut Rng32) -> Self {
        // Rotate smoothly through all four tropical beach events so every cycle feels balanced.
        let next_idx = (prev.kind_index() + 1) % 4;
        match next_idx {
            0 => Self::RainbowShimmer {
                age: 0,
                max_age: rng.range_u32(72, 104) as u16,
            },
            1 => Self::TropicalBirds {
                age: 0,
                max_age: rng.range_u32(90, 120) as u16,
                from_left: (rng.next_u32() & 1) == 0,
            },
            2 => Self::TikiSparks {
                age: 0,
                max_age: rng.range_u32(56, 80) as u16,
                seed: rng.next_u32(),
            },
            _ => Self::OceanBreeze {
                age: 0,
                max_age: rng.range_u32(64, 92) as u16,
            },
        }
    }
}

/// Animated strumming & singing pose of the plump ukulele player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StrumPose {
    /// Right hand sweeping downward across the four ukulele strings.
    DownStrum,
    /// Right hand flicking upward with bright island swing.
    UpStrum,
    /// Relaxed swaying groove between strums.
    SwayRest,
    /// Eyes closed in happy island bliss while singing along to the melody.
    JoyfulSing,
}

/// One floating musical note rising gently from the ukulele sound hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FloatingNote {
    pub(crate) x: i16,
    pub(crate) y: i16,
    pub(crate) age: u16,
    pub(crate) max_age: u16,
    pub(crate) color_idx: u8,
    pub(crate) double_note: bool,
}

impl FloatingNote {
    const fn dormant(wait: u16) -> Self {
        Self {
            x: 164,
            y: 128,
            age: wait,
            max_age: 0,
            color_idx: 0,
            double_note: false,
        }
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.max_age > 0 && self.age < self.max_age
    }

    fn step(&mut self, rng: &mut Rng32) {
        if self.max_age == 0 {
            if self.age == 0 {
                *self = Self::spawn(rng);
            } else {
                self.age -= 1;
            }
            return;
        }
        if self.age + 1 >= self.max_age {
            *self = Self::dormant(rng.range_u32(8, 22) as u16);
        } else {
            self.age += 1;
            if (self.age & 1) == 0 {
                self.y -= 1;
            }
        }
    }

    fn spawn(rng: &mut Rng32) -> Self {
        Self {
            x: rng.range_u32(150, 178) as i16,
            y: rng.range_u32(118, 128) as i16,
            age: 0,
            max_age: rng.range_u32(48, 72) as u16,
            color_idx: (rng.next_u32() % 4) as u8,
            double_note: (rng.next_u32() & 1) == 0,
        }
    }
}

/// One playful Pacific dolphin leaping in a graceful parabolic arc out of the background lagoon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DolphinJump {
    pub(crate) start_x: i16,
    pub(crate) water_y: i16,
    pub(crate) arc_dx: i16,
    pub(crate) arc_height: i16,
    pub(crate) age: u16,
    pub(crate) max_age: u16,
}

impl DolphinJump {
    const fn dormant(wait: u16) -> Self {
        Self {
            start_x: 218,
            water_y: 108,
            arc_dx: 34,
            arc_height: 20,
            age: wait,
            max_age: 0,
        }
    }

    pub(crate) const fn is_active(&self) -> bool {
        self.max_age > 0 && self.age < self.max_age
    }

    fn step(&mut self, right_lagoon: bool, rng: &mut Rng32) -> Option<StereoPan> {
        if self.max_age == 0 {
            if self.age == 0 {
                *self = Self::spawn(right_lagoon, rng);
            } else {
                self.age -= 1;
            }
            return None;
        }
        if self.age + 1 >= self.max_age {
            let entry_x =
                (i32::from(self.start_x) + i32::from(self.arc_dx)).clamp(0, VIRTUAL_WIDTH as i32);
            let pan = ((entry_x * 255) / (VIRTUAL_WIDTH as i32)) as u16;
            *self = Self::dormant(rng.range_u32(28, 72) as u16);
            Some(StereoPan::clamped(pan))
        } else {
            self.age += 1;
            None
        }
    }

    fn spawn(right_lagoon: bool, rng: &mut Rng32) -> Self {
        let leap_right = (rng.next_u32() & 1) == 0;
        let (start_x, arc_dx) = if right_lagoon {
            if leap_right {
                (rng.range_u32(202, 234) as i16, 34)
            } else {
                (rng.range_u32(240, 272) as i16, -34)
            }
        } else if leap_right {
            (rng.range_u32(60, 88) as i16, 32)
        } else {
            (rng.range_u32(96, 122) as i16, -32)
        };
        Self {
            start_x,
            water_y: rng.range_u32(105, 114) as i16,
            arc_dx,
            arc_height: rng.range_u32(18, 24) as i16,
            age: 0,
            max_age: rng.range_u32(34, 44) as u16,
        }
    }
}

/// Hardware-blind, zero-heap Hawaiian Ukulele Beach screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UkuleleScene {
    frame: u32,
    rng: Rng32,
    event: IslandEvent,
    notes: [FloatingNote; MAX_FLOATING_NOTES],
    dolphins: [DolphinJump; MAX_DOLPHINS],
    audio: UkuleleAudioSynth,
}

impl UkuleleScene {
    /// Code-free primary constructor seeded deterministically from `seed_ms`.
    #[must_use]
    pub(crate) const fn seeded(seed_ms: u64) -> Self {
        Self {
            frame: 0,
            rng: Rng32::new(UKULELE_INITIAL_SEED ^ (seed_ms as u32)),
            event: IslandEvent::RainbowShimmer {
                age: 0,
                max_age: 84,
            },
            notes: [
                FloatingNote::dormant(0),
                FloatingNote::dormant(11),
                FloatingNote::dormant(22),
                FloatingNote::dormant(34),
                FloatingNote::dormant(46),
                FloatingNote::dormant(58),
            ],
            dolphins: [DolphinJump::dormant(12), DolphinJump::dormant(34)],
            // Always open with the iconic "Aloha ʻOe" Chorus (section 0).
            audio: UkuleleAudioSynth::with_song(0),
        }
    }

    /// Current animation frame counter (increments at 20 FPS).
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Active tropical island background event for rendering.
    #[must_use]
    pub(crate) const fn event(&self) -> IslandEvent {
        self.event
    }

    /// Floating musical note particles drifting upward from the ukulele.
    #[must_use]
    pub(crate) const fn notes(&self) -> &[FloatingNote; MAX_FLOATING_NOTES] {
        &self.notes
    }

    /// Playful dolphins leaping out of the background Pacific lagoon.
    #[must_use]
    pub(crate) const fn dolphins(&self) -> &[DolphinJump; MAX_DOLPHINS] {
        &self.dolphins
    }

    /// Current strumming & singing pose synchronized to the Hawaiian island strum groove.
    #[must_use]
    pub(crate) const fn strum_pose(&self) -> StrumPose {
        // Every 4th bar, close eyes happily while singing along during the warm chorus swell.
        let bar = self.frame / 48;
        if bar % 4 == 3 && (self.frame % 48) >= 16 && (self.frame % 48) < 36 {
            return StrumPose::JoyfulSing;
        }
        // Classic 8-step island strum cadence (6 frames per step at 20 FPS ≈ 300 ms).
        match (self.frame / 6) % 8 {
            0 | 2 | 6 => StrumPose::DownStrum,
            3 | 5 | 7 => StrumPose::UpStrum,
            _ => StrumPose::SwayRest,
        }
    }

    /// Advances the ukulele beach scene, floating notes, leaping dolphins, and island event director.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        for note in &mut self.notes {
            note.step(&mut self.rng);
        }
        for (idx, dolphin) in self.dolphins.iter_mut().enumerate() {
            if let Some(pan) = dolphin.step(idx == 0, &mut self.rng) {
                self.audio
                    .trigger_island_fx(IslandFxKind::DolphinSplash, pan);
            }
        }
        if let Some((fx, pan)) = self.event.step(&mut self.rng) {
            self.audio.trigger_island_fx(fx, pan);
        }
    }
}

impl AudioSource for UkuleleScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycles_through_island_events_strum_poses_dolphins_and_floating_notes() {
        let mut scene = UkuleleScene::seeded(17_000);

        let mut saw_rainbow = false;
        let mut saw_birds = false;
        let mut saw_sparks = false;
        let mut saw_breeze = false;
        let mut saw_down = false;
        let mut saw_up = false;
        let mut saw_sing = false;
        let mut saw_note = false;
        let mut saw_dolphin_right = false;
        let mut saw_dolphin_left = false;

        for _ in 0..900 {
            scene.step();
            match scene.event() {
                IslandEvent::RainbowShimmer { .. } => saw_rainbow = true,
                IslandEvent::TropicalBirds { .. } => saw_birds = true,
                IslandEvent::TikiSparks { .. } => saw_sparks = true,
                IslandEvent::OceanBreeze { .. } => saw_breeze = true,
            }
            match scene.strum_pose() {
                StrumPose::DownStrum => saw_down = true,
                StrumPose::UpStrum => saw_up = true,
                StrumPose::JoyfulSing => saw_sing = true,
                StrumPose::SwayRest => {}
            }
            if scene.notes().iter().any(FloatingNote::is_active) {
                saw_note = true;
            }
            if scene.dolphins()[0].is_active() {
                saw_dolphin_right = true;
            }
            if scene.dolphins()[1].is_active() {
                saw_dolphin_left = true;
            }
        }

        assert!(saw_rainbow, "must feature shimmering Hawaiian rainbow");
        assert!(saw_birds, "must feature gliding tropical seabirds");
        assert!(saw_sparks, "must feature glowing tiki torch sparks");
        assert!(saw_breeze, "must feature tropical ocean breeze");
        assert!(saw_down, "must strum downward");
        assert!(saw_up, "must strum upward");
        assert!(saw_sing, "must feature joyful singing expression");
        assert!(saw_note, "must emit floating musical notes");
        assert!(saw_dolphin_right, "must leap dolphins in right lagoon");
        assert!(saw_dolphin_left, "must leap dolphins in left lagoon");
    }
}
