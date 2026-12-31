//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap German Kirmes (Funfair / Volksfest)
//! fairground street-organ synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Kirmes
//! screensaver:
//! - Rotating joyful Kirmes Carousel Waltz and lively Volksfest Polka tunes
//! - Bright wooden fairground organ ("Jahrmarkt-Orgel") pipe melody, warm accordion chord
//!   accompaniment, bouncy oom-pah tuba bass, glockenspiel sparkle, and light snare/cymbal beat
//! - Subtle warm fairground crowd ambience bed
//! - Stereo one-shot Kirmes FX: rollercoaster whoosh, prize-booth victory bell, balloon whistle,
//!   and celebratory Volksfest sparkler fountain.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of rotating Kirmes fairground organ tunes (0 = Carousel Waltz, 1 = Volksfest Polka).
pub(crate) const KIRMES_TRACK_COUNT: usize = 2;

/// Number of musical steps per tune loop (`24` steps = 4 bars of 6/8 waltz or bouncy polka).
const STEPS_PER_TRACK: usize = 24;

/// Number of loop passes before rotating to the next fairground tune.
const PASSES_PER_TRACK: u8 = 2;

/// Step duration (`235 ms` -> cheerful ~128 BPM fairground organ cadence).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 235) / 1_000;

/// Fairground organ pipe note decay (`310 ms`).
const ORGAN_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 310) / 1_000;

/// Warm accordion chord swell decay (`240 ms`).
const CHORD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 240) / 1_000;

/// Oom-pah tuba bass decay (`250 ms`).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 250) / 1_000;

/// Glockenspiel sparkle decay (`180 ms`).
const BELL_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 180) / 1_000;

/// Light fairground bass drum duration (`110 ms`).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 110) / 1_000;

/// Crisp wooden block / snare tap duration (`55 ms`).
const SNARE_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 55) / 1_000;

/// 32-entry bright wooden fairground organ pipe wavetable (`-112..=112`).
const WAVE_ORGAN: [i16; 32] = [
    0, 34, 66, 92, 108, 112, 104, 86, 66, 52, 46, 52, 64, 76, 74, 58, 0, -58, -74, -76, -64, -52,
    -46, -52, -66, -86, -104, -112, -108, -92, -66, -34,
];

/// 32-entry warm reedy accordion / brass wavetable (`-114..=114`).
const WAVE_ACCORDION: [i16; 32] = [
    0, 26, 52, 76, 96, 108, 114, 112, 104, 90, 74, 56, 38, 22, 10, 4, 0, -4, -10, -22, -38, -56,
    -74, -90, -104, -112, -114, -108, -96, -76, -52, -26,
];

/// One-shot Kirmes fairground ambient sound effect triggered by [`crate::kirmes_screensaver::KirmesScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KirmesFxKind {
    /// Illuminated rollercoaster rushing across the background track with clack & whoosh.
    CoasterWhoosh { from_left: bool },
    /// Bright classic fairground booth bell (`ding-ding!`) for prize wins or Badger mascot wave.
    PrizeBell,
    /// Playful buoyant balloon pop/chirp as balloons rise into the night sky.
    BalloonPop,
    /// Festive Volksfest sparkler & mini-firework crackle behind the Ferris wheel.
    SparklerFountain,
}

impl KirmesFxKind {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::CoasterWhoosh { .. } => (AUDIO_SAMPLE_RATE_HZ * 22) / 10,
            Self::PrizeBell => (AUDIO_SAMPLE_RATE_HZ * 65) / 100,
            Self::BalloonPop => (AUDIO_SAMPLE_RATE_HZ * 28) / 100,
            Self::SparklerFountain => (AUDIO_SAMPLE_RATE_HZ * 14) / 10,
        }
    }
}

/// Percussion hit on a fairground organ step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FairPerc {
    None,
    BassDrum,
    Snare,
}

/// One step of a 24-step Kirmes fairground organ tune.
#[derive(Clone, Copy)]
struct KirmesStep {
    /// Fairground organ lead melody note in Hz (`0` = hold / rest).
    lead_hz: u16,
    /// Oom-pah tuba bass note in Hz (`0` = none).
    bass_hz: u16,
    /// Accordion chord interval `(root, third)` in Hz (`(0, 0)` = none).
    chord_hz: (u16, u16),
    /// Optional glockenspiel bell accent in Hz (`0` = none).
    bell_hz: u16,
    /// Light marching / waltz percussion accent.
    perc: FairPerc,
}

impl KirmesStep {
    const fn new(
        lead_hz: u16,
        bass_hz: u16,
        chord_hz: (u16, u16),
        bell_hz: u16,
        perc: FairPerc,
    ) -> Self {
        Self {
            lead_hz,
            bass_hz,
            chord_hz,
            bell_hz,
            perc,
        }
    }
}

// Musical note frequencies (Hz) for warm C-major & F-major fairground tunes:
const C3: u16 = 131;
const D3: u16 = 147;
const F3: u16 = 175;
const G3: u16 = 196;
const A3: u16 = 220;
const C4: u16 = 262;
const D4: u16 = 294;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const A4: u16 = 440;
const B4: u16 = 494;
const C5: u16 = 523;
const D5: u16 = 587;
const E5: u16 = 659;
const F5: u16 = 698;
const G5: u16 = 784;
const A5: u16 = 880;
const C6: u16 = 1047;

/// Track 0: Nostalgic German Kirmes Carousel Waltz (3/4 oom-pah-pah feel across 4 bars).
const TRACK_CAROUSEL_WALTZ: [KirmesStep; STEPS_PER_TRACK] = [
    // Bar 1: C major (oom-pah-pah)
    KirmesStep::new(E5, C3, (0, 0), C6, FairPerc::BassDrum),
    KirmesStep::new(0, 0, (C4, E4), 0, FairPerc::None),
    KirmesStep::new(G5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(E5, G3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(C5, 0, (C4, E4), 0, FairPerc::None),
    KirmesStep::new(D5, 0, (C4, E4), 0, FairPerc::Snare),
    // Bar 2: F major
    KirmesStep::new(F5, F3, (0, 0), A5, FairPerc::BassDrum),
    KirmesStep::new(0, 0, (F4, A4), 0, FairPerc::None),
    KirmesStep::new(A5, 0, (F4, A4), 0, FairPerc::Snare),
    KirmesStep::new(G5, C3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(F5, 0, (F4, A4), 0, FairPerc::None),
    KirmesStep::new(E5, 0, (F4, A4), 0, FairPerc::Snare),
    // Bar 3: G7
    KirmesStep::new(D5, G3, (0, 0), G5, FairPerc::BassDrum),
    KirmesStep::new(0, 0, (D4, G4), 0, FairPerc::None),
    KirmesStep::new(F5, 0, (D4, G4), 0, FairPerc::Snare),
    KirmesStep::new(E5, D3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(D5, 0, (D4, G4), 0, FairPerc::None),
    KirmesStep::new(B4, 0, (D4, G4), 0, FairPerc::Snare),
    // Bar 4: C major turnaround
    KirmesStep::new(C5, C3, (0, 0), C6, FairPerc::BassDrum),
    KirmesStep::new(E5, 0, (C4, E4), 0, FairPerc::None),
    KirmesStep::new(G5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(E5, G3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(D5, 0, (D4, G4), 0, FairPerc::None),
    KirmesStep::new(C5, 0, (C4, E4), 0, FairPerc::Snare),
];

/// Track 1: Joyful Volksfest Polka (bouncy 2/4 oom-pah fairground organ melody).
const TRACK_VOLKSFEST_POLKA: [KirmesStep; STEPS_PER_TRACK] = [
    KirmesStep::new(G5, C3, (0, 0), C6, FairPerc::BassDrum),
    KirmesStep::new(E5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(C5, G3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(E5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(G5, C3, (0, 0), G5, FairPerc::BassDrum),
    KirmesStep::new(A5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(G5, G3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(E5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(F5, F3, (0, 0), A5, FairPerc::BassDrum),
    KirmesStep::new(D5, 0, (F4, A4), 0, FairPerc::Snare),
    KirmesStep::new(A4, C3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(D5, 0, (F4, A4), 0, FairPerc::Snare),
    KirmesStep::new(E5, C3, (0, 0), G5, FairPerc::BassDrum),
    KirmesStep::new(C5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(G4, G3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(C5, 0, (C4, E4), 0, FairPerc::Snare),
    KirmesStep::new(D5, G3, (0, 0), G5, FairPerc::BassDrum),
    KirmesStep::new(E5, 0, (D4, G4), 0, FairPerc::Snare),
    KirmesStep::new(F5, D3, (0, 0), 0, FairPerc::BassDrum),
    KirmesStep::new(G5, 0, (D4, G4), 0, FairPerc::Snare),
    KirmesStep::new(E5, A3, (0, 0), C6, FairPerc::BassDrum),
    KirmesStep::new(D5, 0, (D4, G4), 0, FairPerc::Snare),
    KirmesStep::new(C5, C3, (0, 0), C6, FairPerc::BassDrum),
    KirmesStep::new(0, 0, (C4, E4), 0, FairPerc::Snare),
];

const KIRMES_TRACKS: [&[KirmesStep; STEPS_PER_TRACK]; KIRMES_TRACK_COUNT] =
    [&TRACK_CAROUSEL_WALTZ, &TRACK_VOLKSFEST_POLKA];

/// Active one-shot Kirmes fairground FX voice.
#[derive(Clone, Copy, Debug)]
struct ActiveKirmesFx {
    kind: KirmesFxKind,
    pan: StereoPan,
    age: u32,
    duration: u32,
    phase_a: u32,
    phase_b: u32,
    lp_state: i32,
}

impl ActiveKirmesFx {
    fn start(kind: KirmesFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            pan,
            age: 0,
            duration: kind.duration_samples(),
            phase_a: 0,
            phase_b: 0,
            lp_state: 0,
        }
    }

    fn next_stereo(&mut self, rng: &mut Rng32) -> Option<[i32; 2]> {
        if self.age >= self.duration {
            return None;
        }
        let rem = self.duration.saturating_sub(self.age);
        let env = ((rem as u64 * 256) / u64::from(self.duration.max(1))) as i32;
        self.age += 1;

        match self.kind {
            KirmesFxKind::CoasterWhoosh { from_left } => {
                // Smooth stereo sweep across the fairground + rhythmic track clack + air rush.
                let progress = ((self.age as u64 * 255) / u64::from(self.duration.max(1))) as u16;
                let pan_val = if from_left { progress } else { 255 - progress };
                let pan = StereoPan::clamped(pan_val);

                let noise = rng.next_noise_i32() >> 4;
                self.lp_state += (noise - self.lp_state) >> 3;

                // Rhythmic wooden coaster clack-clack every ~95 ms.
                let clack_period = (AUDIO_SAMPLE_RATE_HZ * 95) / 1_000;
                let clack_pos = self.age % clack_period;
                let clack = if clack_pos < 420 {
                    (rng.next_noise_i32() >> 5) * (420 - clack_pos as i32) / 420
                } else {
                    0
                };

                // Bell-shaped envelope peaking in the middle of the pass.
                let half = self.duration / 2;
                let dist_mid = self.age.abs_diff(half);
                let arch =
                    ((half.saturating_sub(dist_mid) as u64 * 256) / u64::from(half.max(1))) as i32;
                let sample = ((self.lp_state * 3 + clack * 4) * arch) >> 8;
                Some(pan.apply(sample))
            }
            KirmesFxKind::PrizeBell => {
                // Bright double-ring fairground prize bell (`ding-ding!`).
                let half = self.duration / 2;
                let local_age = if self.age < half {
                    self.age
                } else {
                    self.age - half
                };
                let local_env =
                    ((half.saturating_sub(local_age) as u64 * 256) / u64::from(half.max(1))) as i32;
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(1_568)); // G6
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(2_349)); // D7 overtone
                let a = i32::from(WAVE_TRI[(self.phase_a >> 27) as usize]);
                let b = i32::from(WAVE_TRI[(self.phase_b >> 27) as usize]);
                let sample = ((a * 16 + b * 9) * local_env) >> 8;
                Some(self.pan.apply(sample))
            }
            KirmesFxKind::BalloonPop => {
                // Rising buoyant slide + tiny crisp pop.
                let hz = (420 + ((self.age * 520) / self.duration.max(1))) as u16;
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(hz));
                let tone = i32::from(WAVE_TRI[(self.phase_a >> 27) as usize]);
                let pop = if self.age < 380 {
                    (rng.next_noise_i32() >> 4) * (380 - self.age as i32) / 380
                } else {
                    0
                };
                let sample = (((tone * 14) + pop * 4) * env) >> 8;
                Some(self.pan.apply(sample))
            }
            KirmesFxKind::SparklerFountain => {
                // Initial thump + festive golden firework crackle sparks.
                let thump = if self.age < 1_800 {
                    self.phase_a = self.phase_a.wrapping_add(freq_to_inc(110));
                    let t = i32::from(WAVE_TRI[(self.phase_a >> 27) as usize]);
                    (t * 18 * (1_800 - self.age as i32)) / 1_800
                } else {
                    0
                };
                let raw = rng.next_noise_i32();
                // Intermittent crisp sparkles.
                let crackle = if (rng.next_u32() & 0x1F) == 0 {
                    raw >> 3
                } else {
                    raw >> 6
                };
                let sample = thump + ((crackle * env) >> 8);
                Some(self.pan.apply(sample))
            }
        }
    }
}

/// Zero-heap, `#![no_std]` German Kirmes fairground organ stereo synthesizer (`48 kHz` PCM).
#[derive(Clone, Copy, Debug)]
pub(crate) struct KirmesAudioSynth {
    track_idx: usize,
    step_idx: usize,
    pass_count: u8,
    step_sample: u32,

    lead_phase: u32,
    lead_inc: u32,
    lead_env: u32,

    // Slight detuned second pipe for authentic warm wooden street-organ chorus!
    lead_chorus_phase: u32,
    lead_chorus_inc: u32,

    bass_phase: u32,
    bass_inc: u32,
    bass_env: u32,

    chord_a_phase: u32,
    chord_a_inc: u32,
    chord_b_phase: u32,
    chord_b_inc: u32,
    chord_env: u32,

    bell_phase: u32,
    bell_inc: u32,
    bell_env: u32,

    kick_env: u32,
    kick_phase: u32,
    snare_env: u32,

    // Subtle warm fairground crowd murmur low-pass filter state.
    crowd_lp_l: i32,
    crowd_lp_r: i32,

    rng: Rng32,
    active_fx: Option<ActiveKirmesFx>,
}

impl KirmesAudioSynth {
    /// Creates a Kirmes fairground organ synth starting on `initial_track % KIRMES_TRACK_COUNT`.
    #[must_use]
    pub(crate) fn with_track(initial_track: usize) -> Self {
        let mut synth = Self {
            track_idx: initial_track % KIRMES_TRACK_COUNT,
            step_idx: 0,
            pass_count: 0,
            step_sample: 0,
            lead_phase: 0,
            lead_inc: 0,
            lead_env: 0,
            lead_chorus_phase: 0,
            lead_chorus_inc: 0,
            bass_phase: 0,
            bass_inc: 0,
            bass_env: 0,
            chord_a_phase: 0,
            chord_a_inc: 0,
            chord_b_phase: 0,
            chord_b_inc: 0,
            chord_env: 0,
            bell_phase: 0,
            bell_inc: 0,
            bell_env: 0,
            kick_env: 0,
            kick_phase: 0,
            snare_env: 0,
            crowd_lp_l: 0,
            crowd_lp_r: 0,
            rng: Rng32::new(0x4B1A_5E57 ^ (initial_track as u32).wrapping_mul(0x9E37_79B9)),
            active_fx: None,
        };
        synth.trigger_current_step();
        synth
    }

    /// Triggers a one-shot Kirmes fairground sound effect panned at `pan`.
    pub(crate) fn trigger_fx(&mut self, kind: KirmesFxKind, pan: StereoPan) {
        self.active_fx = Some(ActiveKirmesFx::start(kind, pan));
    }

    fn trigger_current_step(&mut self) {
        let step = KIRMES_TRACKS[self.track_idx][self.step_idx];
        if step.lead_hz > 0 {
            self.lead_inc = freq_to_inc(step.lead_hz);
            // Classic street-organ slightly detuned twin-pipe shimmer (+3 Hz).
            self.lead_chorus_inc = freq_to_inc(step.lead_hz + 3);
            self.lead_env = ORGAN_DECAY_SAMPLES;
        }
        if step.bass_hz > 0 {
            self.bass_inc = freq_to_inc(step.bass_hz);
            self.bass_env = BASS_DECAY_SAMPLES;
        }
        if step.chord_hz.0 > 0 && step.chord_hz.1 > 0 {
            self.chord_a_inc = freq_to_inc(step.chord_hz.0);
            self.chord_b_inc = freq_to_inc(step.chord_hz.1);
            self.chord_env = CHORD_DECAY_SAMPLES;
        }
        if step.bell_hz > 0 {
            self.bell_inc = freq_to_inc(step.bell_hz);
            self.bell_env = BELL_DECAY_SAMPLES;
        }
        match step.perc {
            FairPerc::BassDrum => {
                self.kick_env = KICK_SAMPLES;
                self.kick_phase = 0;
            }
            FairPerc::Snare => {
                self.snare_env = SNARE_SAMPLES;
            }
            FairPerc::None => {}
        }
    }

    fn advance_step(&mut self) {
        self.step_idx += 1;
        if self.step_idx >= STEPS_PER_TRACK {
            self.step_idx = 0;
            self.pass_count += 1;
            if self.pass_count >= PASSES_PER_TRACK {
                self.pass_count = 0;
                self.track_idx = (self.track_idx + 1) % KIRMES_TRACK_COUNT;
            }
        }
        self.trigger_current_step();
    }
}

impl AudioSource for KirmesAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            self.step_sample += 1;
            if self.step_sample >= STEP_SAMPLES {
                self.step_sample = 0;
                self.advance_step();
            }

            let mut mix_l: i32 = 0;
            let mut mix_r: i32 = 0;

            // 1. Twin-pipe fairground street-organ lead (gentle stereo spread).
            if self.lead_env > 0 {
                self.lead_phase = self.lead_phase.wrapping_add(self.lead_inc);
                self.lead_chorus_phase = self.lead_chorus_phase.wrapping_add(self.lead_chorus_inc);
                let env = ((self.lead_env as u64 * 256) / u64::from(ORGAN_DECAY_SAMPLES)) as i32;
                let pipe_a = i32::from(WAVE_ORGAN[(self.lead_phase >> 27) as usize]);
                let pipe_b = i32::from(WAVE_ORGAN[(self.lead_chorus_phase >> 27) as usize]);
                mix_l += ((pipe_a * 14 + pipe_b * 8) * env) >> 8;
                mix_r += ((pipe_a * 8 + pipe_b * 14) * env) >> 8;
                self.lead_env -= 1;
            }

            // 2. Warm oom-pah tuba bass (centered).
            if self.bass_env > 0 {
                self.bass_phase = self.bass_phase.wrapping_add(self.bass_inc);
                let env = ((self.bass_env as u64 * 256) / u64::from(BASS_DECAY_SAMPLES)) as i32;
                let bass = i32::from(WAVE_TRI[(self.bass_phase >> 27) as usize]);
                let val = (bass * 20 * env) >> 8;
                mix_l += val;
                mix_r += val;
                self.bass_env -= 1;
            }

            // 3. Off-beat reedy accordion chord stabs (wide stereo).
            if self.chord_env > 0 {
                self.chord_a_phase = self.chord_a_phase.wrapping_add(self.chord_a_inc);
                self.chord_b_phase = self.chord_b_phase.wrapping_add(self.chord_b_inc);
                let env = ((self.chord_env as u64 * 256) / u64::from(CHORD_DECAY_SAMPLES)) as i32;
                let ca = i32::from(WAVE_ACCORDION[(self.chord_a_phase >> 27) as usize]);
                let cb = i32::from(WAVE_ACCORDION[(self.chord_b_phase >> 27) as usize]);
                mix_l += ((ca * 10 + cb * 5) * env) >> 8;
                mix_r += ((ca * 5 + cb * 10) * env) >> 8;
                self.chord_env -= 1;
            }

            // 4. Sparkling carousel glockenspiel bell accents.
            if self.bell_env > 0 {
                self.bell_phase = self.bell_phase.wrapping_add(self.bell_inc);
                let env = ((self.bell_env as u64 * 256) / u64::from(BELL_DECAY_SAMPLES)) as i32;
                let bell = i32::from(WAVE_TRI[(self.bell_phase >> 27) as usize]);
                let val = (bell * 10 * env) >> 8;
                mix_l += val;
                mix_r += (val * 3) / 4;
                self.bell_env -= 1;
            }

            // 5. Light fairground bass drum & wooden snare tap.
            if self.kick_env > 0 {
                let env = ((self.kick_env as u64 * 256) / u64::from(KICK_SAMPLES)) as i32;
                let hz = (58 + ((self.kick_env * 64) / KICK_SAMPLES)) as u16;
                self.kick_phase = self.kick_phase.wrapping_add(freq_to_inc(hz));
                let k = i32::from(WAVE_TRI[(self.kick_phase >> 27) as usize]);
                let val = (k * 16 * env) >> 8;
                mix_l += val;
                mix_r += val;
                self.kick_env -= 1;
            }
            if self.snare_env > 0 {
                let env = ((self.snare_env as u64 * 256) / u64::from(SNARE_SAMPLES)) as i32;
                let n = ((self.rng.next_noise_i32() >> 5) * env) >> 8;
                mix_l += n;
                mix_r += n;
                self.snare_env -= 1;
            }

            // 6. Subtle warm fairground crowd hum bed.
            let nl = self.rng.next_noise_i32() >> 7;
            let nr = self.rng.next_noise_i32() >> 7;
            self.crowd_lp_l += (nl - self.crowd_lp_l) >> 4;
            self.crowd_lp_r += (nr - self.crowd_lp_r) >> 4;
            mix_l += self.crowd_lp_l;
            mix_r += self.crowd_lp_r;

            // 7. Optional active Kirmes event FX.
            if let Some(mut fx) = self.active_fx {
                if let Some([fl, fr]) = fx.next_stereo(&mut self.rng) {
                    mix_l += fl;
                    mix_r += fr;
                    self.active_fx = Some(fx);
                } else {
                    self.active_fx = None;
                }
            }

            *frame = [
                mix_l.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
                mix_r.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kirmes_organ_produces_audible_stereo_pcm_and_fx() {
        let mut synth = KirmesAudioSynth::with_track(0);
        synth.trigger_fx(KirmesFxKind::PrizeBell, StereoPan::clamped(160));
        let mut pcm = [[0i16; 2]; 512];
        let mut peak = 0u16;
        let mut stereo_diff = false;
        for _ in 0..8 {
            synth.mix_stereo_i16(&mut pcm);
            for &[l, r] in &pcm {
                peak = peak.max(l.unsigned_abs().max(r.unsigned_abs()));
                if l != r {
                    stereo_diff = true;
                }
            }
        }
        assert!(
            peak > 1_200,
            "Kirmes fairground organ audio must be clearly audible (peak={peak})"
        );
        assert!(stereo_diff, "Kirmes organ & FX must produce stereo output");

        // Exercise all remaining FX variants cleanly.
        for fx in [
            KirmesFxKind::CoasterWhoosh { from_left: true },
            KirmesFxKind::BalloonPop,
            KirmesFxKind::SparklerFountain,
        ] {
            synth.trigger_fx(fx, StereoPan::clamped(96));
            synth.mix_stereo_i16(&mut pcm);
        }
    }
}
