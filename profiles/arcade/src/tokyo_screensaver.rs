//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap simulation for the Badger Arcade
//! Tokyo Rain & Neon Ramen Stand screensaver:
//! - Rising wispy ramen steam plumes from the simmering broth pot and steaming bowls
//! - Animated ramen chef poses (stirring pot, lifting noodles, ladling broth, nodding to Lo-Fi beat)
//! - Rotating Tokyo neon alleyway events: elevated Shinkansen/monorail gliding across the
//!   background viaduct, pedestrians walking past with colorful umbrellas, warm wok steam flares,
//!   and playful stray alley cat / little Badger mascot cameos sniffing by the ramen counter
//! - Live Lo-Fi Rhodes & stereo rainfall audio via [`TokyoAudioSynth`].

use badger_abi::AudioSource;

use crate::screensaver::{Rng32, VIRTUAL_WIDTH};
use crate::screensaver_audio::StereoPan;
use crate::tokyo_audio::{TokyoAudioSynth, TokyoFxKind, TOKYO_TRACK_COUNT};

const TOKYO_INITIAL_SEED: u32 = 0x70C7_04AF;

/// Fixed number of rising ramen steam puffs (zero-heap).
pub(crate) const MAX_STEAM_PUFFS: usize = 8;

/// Fixed number of rain puddle ripples on the wet neon-reflective street (zero-heap).
pub(crate) const MAX_PUDDLE_RIPPLES: usize = 5;

/// Animated ramen chef pose behind the wooden street stall counter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChefPose {
    /// Stirring the simmering tonkotsu broth pot gently.
    Stirring,
    /// Lifting steaming golden ramen noodles high with chopsticks.
    LiftingNoodles,
    /// Ladling hot broth into a waiting ceramic bowl.
    LadlingBroth,
    /// Nodding happily to the late-night Lo-Fi groove.
    Nodding,
}

/// One rising wispy steam puff drifting upward from the ramen pot or counter bowls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SteamPuff {
    x: i32,
    y: i32,
    age: u16,
    max_age: u16,
    drift_phase: u8,
}

impl SteamPuff {
    fn spawn(origin_x: i32, origin_y: i32, rng: &mut Rng32) -> Self {
        let jitter = (rng.next_u32() % 5) as i32 - 2;
        Self {
            x: origin_x + jitter,
            y: origin_y,
            age: 0,
            max_age: 26 + (rng.next_u32() % 18) as u16,
            drift_phase: (rng.next_u32() & 0x0F) as u8,
        }
    }

    fn step(&mut self, origin_x: i32, origin_y: i32, rng: &mut Rng32) {
        self.age += 1;
        if self.age >= self.max_age {
            *self = Self::spawn(origin_x, origin_y, rng);
            return;
        }
        if self.age % 2 == 0 {
            self.y -= 1;
        }
        if self.age % 5 == 0 {
            let sway = ((self.age as u8).wrapping_add(self.drift_phase) / 4) & 3;
            match sway {
                0 => self.x += 1,
                2 => self.x -= 1,
                _ => {}
            }
        }
    }

    /// Virtual `x` coordinate of the steam puff.
    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        self.x
    }

    /// Virtual `y` coordinate of the steam puff.
    #[must_use]
    pub(crate) const fn y(self) -> i32 {
        self.y
    }

    /// Remaining brightness fraction (`0..=255`) as the steam rises and dissipates.
    #[must_use]
    pub(crate) fn alpha(self) -> u16 {
        let rem = self.max_age.saturating_sub(self.age);
        ((rem * 255) / self.max_age.max(1)).min(255)
    }
}

/// One expanding raindrop puddle ripple on the wet neon street (`y = 152..176`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PuddleRipple {
    x: i32,
    y: i32,
    age: u8,
    max_age: u8,
}

impl PuddleRipple {
    fn spawn(rng: &mut Rng32) -> Self {
        Self {
            x: 24 + (rng.next_u32() % (VIRTUAL_WIDTH - 48)) as i32,
            y: 152 + (rng.next_u32() % 23) as i32,
            age: 0,
            max_age: 14 + (rng.next_u32() % 10) as u8,
        }
    }

    fn step(&mut self, rng: &mut Rng32) {
        self.age += 1;
        if self.age >= self.max_age {
            *self = Self::spawn(rng);
        }
    }

    #[must_use]
    pub(crate) const fn x(self) -> i32 {
        self.x
    }

    #[must_use]
    pub(crate) const fn y(self) -> i32 {
        self.y
    }

    /// Current horizontal ellipse radius in virtual pixels.
    #[must_use]
    pub(crate) const fn radius(self) -> i32 {
        1 + (self.age as i32) / 2
    }

    /// Remaining fade brightness (`0..=255`).
    #[must_use]
    pub(crate) fn alpha(self) -> u16 {
        let rem = self.max_age.saturating_sub(self.age) as u16;
        (rem * 255) / (self.max_age.max(1) as u16)
    }
}

/// Active Tokyo neon alleyway background/midground event cycling continuously.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AlleyEvent {
    /// Sleek illuminated Tokyo Shinkansen / monorail gliding across the elevated viaduct.
    ElevatedTrain { x: i32, from_left: bool },
    /// Late-night pedestrian walking past the alley under a colorful glowing umbrella.
    UmbrellaWalk {
        x: i32,
        from_left: bool,
        color_idx: u8,
    },
    /// Cute stray alley cat or little Badger mascot trotting up to the warm ramen stall to sniff
    /// the delicious broth aroma.
    CounterVisitor {
        age: u16,
        max_age: u16,
        is_badger: bool,
    },
    /// Warm golden steam & wok sizzle flare behind the noren curtain as a fresh bowl is ladled.
    WokFlare { age: u16, max_age: u16 },
}

impl AlleyEvent {
    fn spawn(prev: Self, rng: &mut Rng32) -> Self {
        let roll = rng.next_u32() % 4;
        let pick = match prev {
            Self::ElevatedTrain { .. } if roll == 0 => 1,
            Self::UmbrellaWalk { .. } if roll == 1 => 2,
            Self::CounterVisitor { .. } if roll == 2 => 3,
            Self::WokFlare { .. } if roll == 3 => 0,
            _ => roll,
        };

        match pick {
            0 => {
                let from_left = (rng.next_u32() & 1) == 0;
                Self::ElevatedTrain {
                    x: if from_left {
                        -128
                    } else {
                        VIRTUAL_WIDTH as i32 + 12
                    },
                    from_left,
                }
            }
            1 => {
                let from_left = (rng.next_u32() & 1) == 0;
                Self::UmbrellaWalk {
                    x: if from_left {
                        -24
                    } else {
                        VIRTUAL_WIDTH as i32 + 24
                    },
                    from_left,
                    color_idx: (rng.next_u32() % 4) as u8,
                }
            }
            2 => Self::CounterVisitor {
                age: 0,
                max_age: 130,
                is_badger: (rng.next_u32() & 1) == 0,
            },
            _ => Self::WokFlare {
                age: 0,
                max_age: 72,
            },
        }
    }

    fn fx_for_start(self) -> (TokyoFxKind, StereoPan) {
        match self {
            Self::ElevatedTrain { from_left, .. } => (
                TokyoFxKind::TrainPass { from_left },
                StereoPan::clamped(if from_left { 64 } else { 192 }),
            ),
            Self::UmbrellaWalk { from_left, .. } => (
                TokyoFxKind::UmbrellaPatter,
                StereoPan::clamped(if from_left { 76 } else { 180 }),
            ),
            Self::CounterVisitor { is_badger, .. } => (
                TokyoFxKind::VisitorChirp { is_badger },
                StereoPan::clamped(168),
            ),
            Self::WokFlare { .. } => (TokyoFxKind::WokSizzle, StereoPan::clamped(128)),
        }
    }

    fn step(&mut self, rng: &mut Rng32) -> Option<(TokyoFxKind, StereoPan)> {
        let finished = match self {
            Self::ElevatedTrain { x, from_left } => {
                if *from_left {
                    *x += 4;
                    *x > VIRTUAL_WIDTH as i32 + 24
                } else {
                    *x -= 4;
                    *x < -140
                }
            }
            Self::UmbrellaWalk { x, from_left, .. } => {
                if *from_left {
                    *x += 2;
                    *x > VIRTUAL_WIDTH as i32 + 28
                } else {
                    *x -= 2;
                    *x < -30
                }
            }
            Self::CounterVisitor { age, max_age, .. } | Self::WokFlare { age, max_age } => {
                *age += 1;
                *age >= *max_age
            }
        };

        if finished {
            *self = Self::spawn(*self, rng);
            Some(self.fx_for_start())
        } else {
            None
        }
    }
}

/// Steam emitter anchors `(x, y)` on the ramen stall (broth pot + steaming bowls on counter).
const STEAM_ORIGINS: [(i32, i32); MAX_STEAM_PUFFS] = [
    (138, 108),
    (144, 106),
    (150, 108),
    (124, 118),
    (168, 118),
    (184, 118),
    (142, 104),
    (176, 117),
];

/// Hardware-blind, zero-heap Tokyo Rain & Neon Ramen Stand screensaver simulation state.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TokyoScene {
    frame: u32,
    rng: Rng32,
    event: AlleyEvent,
    steam: [SteamPuff; MAX_STEAM_PUFFS],
    ripples: [PuddleRipple; MAX_PUDDLE_RIPPLES],
    audio: TokyoAudioSynth,
}

impl TokyoScene {
    /// Seeds a deterministic Tokyo Rain & Neon Ramen Stand scene from monotonic `seed_ms`.
    #[must_use]
    pub(crate) fn seeded(seed_ms: u64) -> Self {
        let seed = TOKYO_INITIAL_SEED ^ (seed_ms as u32) ^ ((seed_ms >> 32) as u32);
        let mut rng = Rng32::new(seed);
        let track = (seed as usize) % TOKYO_TRACK_COUNT;

        let mut steam = [SteamPuff {
            x: 144,
            y: 108,
            age: 0,
            max_age: 30,
            drift_phase: 0,
        }; MAX_STEAM_PUFFS];
        for (i, puff) in steam.iter_mut().enumerate() {
            let (ox, oy) = STEAM_ORIGINS[i];
            let mut p = SteamPuff::spawn(ox, oy, &mut rng);
            // Stagger initial steam ages so plumes are already rising gracefully on frame 0.
            let pre_age = ((i as u16) * 4) % p.max_age.max(1);
            p.age = pre_age;
            p.y -= (pre_age as i32) / 2;
            *puff = p;
        }

        let mut ripples = [PuddleRipple {
            x: 160,
            y: 162,
            age: 0,
            max_age: 16,
        }; MAX_PUDDLE_RIPPLES];
        for (i, ripple) in ripples.iter_mut().enumerate() {
            let mut r = PuddleRipple::spawn(&mut rng);
            r.age = ((i as u8) * 3) % r.max_age.max(1);
            *ripple = r;
        }

        let mut audio = TokyoAudioSynth::with_track(track);
        let initial_event = AlleyEvent::ElevatedTrain {
            x: -60,
            from_left: true,
        };
        let (fx, pan) = initial_event.fx_for_start();
        audio.trigger_fx(fx, pan);

        Self {
            frame: 0,
            rng,
            event: initial_event,
            steam,
            ripples,
            audio,
        }
    }

    /// Monotonic 20 FPS animation frame counter.
    #[must_use]
    pub(crate) const fn frame(&self) -> u32 {
        self.frame
    }

    /// Currently active Tokyo alleyway background/midground event.
    #[must_use]
    pub(crate) const fn event(&self) -> AlleyEvent {
        self.event
    }

    /// Rising wispy steam plumes above the ramen pot and counter bowls.
    #[must_use]
    pub(crate) const fn steam(&self) -> &[SteamPuff; MAX_STEAM_PUFFS] {
        &self.steam
    }

    /// Expanding rain puddle ripples on the wet neon street.
    #[must_use]
    pub(crate) const fn ripples(&self) -> &[PuddleRipple; MAX_PUDDLE_RIPPLES] {
        &self.ripples
    }

    /// Current animated ramen chef pose synchronized to the late-night beat.
    #[must_use]
    pub(crate) const fn chef_pose(&self) -> ChefPose {
        if matches!(self.event, AlleyEvent::WokFlare { .. }) {
            return ChefPose::LadlingBroth;
        }
        match (self.frame / 18) % 4 {
            0 => ChefPose::Stirring,
            1 => ChefPose::LiftingNoodles,
            2 => ChefPose::LadlingBroth,
            _ => ChefPose::Nodding,
        }
    }

    /// Advances the Tokyo Rain & Neon Ramen Stand simulation by one 20 FPS frame.
    pub(crate) fn step(&mut self) {
        self.frame = self.frame.wrapping_add(1);

        for (i, puff) in self.steam.iter_mut().enumerate() {
            let (ox, oy) = STEAM_ORIGINS[i];
            puff.step(ox, oy, &mut self.rng);
        }

        for ripple in &mut self.ripples {
            ripple.step(&mut self.rng);
        }

        if let Some((fx, pan)) = self.event.step(&mut self.rng) {
            self.audio.trigger_fx(fx, pan);
        }
    }
}

impl AudioSource for TokyoScene {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        self.audio.mix_stereo_i16(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokyo_scene_cycles_alley_events_steam_and_synthesizes_audio() {
        let mut scene = TokyoScene::seeded(42_000);
        let mut saw_train = false;
        let mut saw_other_event = false;

        for _ in 0..320 {
            match scene.event() {
                AlleyEvent::ElevatedTrain { .. } => saw_train = true,
                AlleyEvent::UmbrellaWalk { .. }
                | AlleyEvent::CounterVisitor { .. }
                | AlleyEvent::WokFlare { .. } => saw_other_event = true,
            }
            scene.step();
        }

        assert!(saw_train, "elevated Tokyo train must glide across viaduct");
        assert!(
            saw_other_event,
            "alley event director must rotate into umbrellas, visitors, or wok flares"
        );

        let mut pcm = [[0i16; 2]; 256];
        scene.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(peak > 500, "Tokyo Lo-Fi & rain audio must be audible");
    }
}
