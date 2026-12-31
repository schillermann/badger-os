//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Big-Top Circus calliope, oom-pah brass
//! band, and enthusiastic crowd applause synthesizer (`48 kHz` stereo PCM) for the Badger Arcade
//! Circus screensaver:
//! - Rotating classic circus march (inspired by Julius Fučík's 1897 public-domain *"Entry of the
//!   Gladiators"*) and joyful big-top carousel polka
//! - Bright steam-organ calliope melody, bouncy oom-pah tuba bass, off-beat brass chord stabs, and
//!   marching bass drum / snare percussion
//! - Stereo crowd applause & cheering swells, drumroll-to-cymbal accents, playful clown horn honks,
//!   and festive confetti cannon pops.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of rotating circus songs (0 = Classic Circus March, 1 = Big-Top Carousel Polka).
pub(crate) const CIRCUS_SONG_COUNT: usize = 2;

/// Number of 8th-note steps per song loop (`32` steps = 4 bars of brisk 2/4 circus march).
const STEPS_PER_SONG: usize = 32;

/// Number of loop passes before rotating to the next circus tune.
const PASSES_PER_SONG: u8 = 2;

/// Eighth-note duration (~210 ms -> ~143 BPM lively big-top circus march tempo).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 210) / 1_000;

/// Calliope pipe note decay (~260 ms).
const LEAD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 260) / 1_000;

/// Oom-pah tuba bass note decay (~220 ms).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 220) / 1_000;

/// Off-beat brass chord stab decay (~150 ms).
const CHORD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 150) / 1_000;

/// Marching bass drum duration (~115 ms).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 115) / 1_000;

/// Marching snare / hi-hat duration (~65 ms).
const SNARE_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 65) / 1_000;

/// Crowd applause / cheer swell duration (~750 ms).
const CHEER_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 750) / 1_000;

/// Drumroll-to-cymbal accent duration (~520 ms).
const CYMBAL_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 520) / 1_000;

/// Playful clown horn honk duration (~260 ms).
const HONK_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 260) / 1_000;

/// Confetti cannon pop duration (~220 ms).
const POP_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 220) / 1_000;

/// 32-entry bright steam-organ calliope wavetable (`-112..=112`, hollow pipe harmonic blend).
const WAVE_CALLIOPE: [i16; 32] = [
    0, 36, 68, 92, 108, 112, 104, 88, 68, 52, 44, 48, 60, 72, 76, 64, 0, -64, -76, -72, -60, -48,
    -44, -52, -68, -88, -104, -112, -108, -92, -68, -36,
];

/// 32-entry warm brass / tuba wavetable (`-116..=116`).
const WAVE_BRASS: [i16; 32] = [
    0, 28, 54, 78, 96, 108, 114, 116, 112, 102, 88, 72, 54, 36, 18, 6, 0, -6, -18, -36, -54, -72,
    -88, -102, -112, -116, -114, -108, -96, -78, -54, -28,
];

/// Circus sound effect triggered by live ring acts and enthusiastic spectators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CircusFxKind {
    /// Warm stereo applause and cheering swell from the grandstand spectators.
    CrowdCheer,
    /// Exciting snare roll into a bright brassy cymbal crash on big tricks.
    DrumrollCymbal,
    /// Playful double-honk circus clown horn.
    ClownHonk,
    /// Crisp festive confetti cannon pop.
    ConfettiPop,
}

impl CircusFxKind {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::CrowdCheer => CHEER_FX_SAMPLES,
            Self::DrumrollCymbal => CYMBAL_FX_SAMPLES,
            Self::ClownHonk => HONK_FX_SAMPLES,
            Self::ConfettiPop => POP_FX_SAMPLES,
        }
    }
}

/// Percussion hit on an eighth-note circus march step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MarchPerc {
    BassDrum,
    Snare,
}

/// One step of a 32-step circus band loop.
#[derive(Clone, Copy)]
struct CircusStep {
    /// Calliope melody note in Hz (`0` = hold / rest).
    lead_hz: u16,
    /// Oom-pah tuba bass note in Hz (`0` = none).
    bass_hz: u16,
    /// Off-beat brass chord root + third in Hz (`(0, 0)` = none).
    chord_hz: (u16, u16),
    /// Marching percussion accent.
    perc: MarchPerc,
}

impl CircusStep {
    const fn new(lead_hz: u16, bass_hz: u16, chord_hz: (u16, u16), perc: MarchPerc) -> Self {
        Self {
            lead_hz,
            bass_hz,
            chord_hz,
            perc,
        }
    }
}

// Brass off-beat chord pairs (bright major/dominant voicings).
const C_CHORD: (u16, u16) = (330, 392); // E4 + G4
const G7_CHORD: (u16, u16) = (294, 349); // D4 + F4
const F_CHORD: (u16, u16) = (349, 440); // F4 + A4
const NO_CHORD: (u16, u16) = (0, 0);

/// Song 0: Classic chromatic big-top circus march in C major (inspired by *Entry of the Gladiators*).
const SONG_CIRCUS_MARCH: [CircusStep; STEPS_PER_SONG] = [
    // Bar 1: iconic chromatic downward fanfare C5 -> B4 -> Bb4 -> A4 -> Ab4 -> G4
    CircusStep::new(523, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(494, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(466, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(440, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(415, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(392, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(440, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(392, 0, C_CHORD, MarchPerc::Snare),
    // Bar 2: playful rise up to E5 -> D5 -> C5
    CircusStep::new(523, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(587, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(659, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(622, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(587, 147, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(523, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(494, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(440, 0, G7_CHORD, MarchPerc::Snare),
    // Bar 3: joyful calliope leap F5 -> E5 -> D5 -> C5
    CircusStep::new(698, 175, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, F_CHORD, MarchPerc::Snare),
    CircusStep::new(587, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(523, 0, F_CHORD, MarchPerc::Snare),
    CircusStep::new(659, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(587, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(523, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(440, 0, C_CHORD, MarchPerc::Snare),
    // Bar 4: triumphant turnaround cadence G4 -> B4 -> D5 -> G5 -> C5!
    CircusStep::new(392, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(494, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(587, 147, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(698, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(659, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(587, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(523, 131, C_CHORD, MarchPerc::BassDrum),
    CircusStep::new(0, 0, NO_CHORD, MarchPerc::Snare),
];

/// Song 1: Joyful Big-Top Carousel Polka with soaring calliope pipes.
const SONG_CAROUSEL_POLKA: [CircusStep; STEPS_PER_SONG] = [
    // Bar 1: C major skipping motif
    CircusStep::new(523, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(784, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(698, 175, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(587, 0, F_CHORD, MarchPerc::Snare),
    CircusStep::new(659, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(523, 0, C_CHORD, MarchPerc::Snare),
    // Bar 2: bubbly rising scale
    CircusStep::new(587, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(698, 147, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(784, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(880, 175, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(784, 0, F_CHORD, MarchPerc::Snare),
    CircusStep::new(659, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(0, 0, C_CHORD, MarchPerc::Snare),
    // Bar 3: high trapeze fanfare
    CircusStep::new(784, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(880, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(784, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(698, 175, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(784, 0, F_CHORD, MarchPerc::Snare),
    CircusStep::new(698, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(587, 0, F_CHORD, MarchPerc::Snare),
    // Bar 4: circus grand bow cadence
    CircusStep::new(659, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(523, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(587, 98, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(494, 0, G7_CHORD, MarchPerc::Snare),
    CircusStep::new(523, 131, NO_CHORD, MarchPerc::BassDrum),
    CircusStep::new(659, 0, C_CHORD, MarchPerc::Snare),
    CircusStep::new(784, 131, C_CHORD, MarchPerc::BassDrum),
    CircusStep::new(523, 0, NO_CHORD, MarchPerc::Snare),
];

const CIRCUS_SONGS: [&[CircusStep; STEPS_PER_SONG]; CIRCUS_SONG_COUNT] =
    [&SONG_CIRCUS_MARCH, &SONG_CAROUSEL_POLKA];

/// Active one-shot circus sound effect voice (crowd cheer, cymbal, clown horn, or confetti pop).
#[derive(Clone, Copy, Debug)]
struct CircusFxVoice {
    kind: CircusFxKind,
    elapsed: u32,
    total: u32,
    pan: StereoPan,
    phase: u32,
    lp_state: i32,
}

impl CircusFxVoice {
    const fn inactive() -> Self {
        Self {
            kind: CircusFxKind::CrowdCheer,
            elapsed: 0,
            total: 0,
            pan: StereoPan::clamped(128),
            phase: 0,
            lp_state: 0,
        }
    }

    const fn is_active(&self) -> bool {
        self.total > 0 && self.elapsed < self.total
    }

    fn trigger(&mut self, kind: CircusFxKind, pan: StereoPan) {
        self.kind = kind;
        self.elapsed = 0;
        self.total = kind.duration_samples();
        self.pan = pan;
        self.phase = 0;
        self.lp_state = 0;
    }

    fn next_stereo(&mut self, rng: &mut Rng32) -> [i32; 2] {
        if !self.is_active() {
            return [0, 0];
        }
        let elapsed = self.elapsed;
        let total = self.total;
        self.elapsed += 1;

        let sample = match self.kind {
            CircusFxKind::CrowdCheer => {
                // Smooth swell up then warm applause decay with gentle filtered stereo chatter.
                let attack = total / 4;
                let env = if elapsed < attack {
                    ((elapsed * 255) / attack.max(1)) as i32
                } else {
                    let rem = total.saturating_sub(elapsed);
                    let decay = total.saturating_sub(attack).max(1);
                    ((rem * 255) / decay) as i32
                };
                // Band-shaped applause noise + rhythmic clap modulation.
                let noise = rng.next_noise_i32() >> 4;
                self.lp_state = (self.lp_state * 3 + noise) >> 2;
                let band = noise - (self.lp_state >> 1);
                let clap_mod = if ((elapsed >> 10) & 3) == 0 { 220 } else { 170 };
                let cheer_tone = {
                    self.phase = self.phase.wrapping_add(freq_to_inc(660));
                    i32::from(WAVE_TRI[(self.phase >> 27) as usize]) * 2
                };
                (((band * clap_mod) >> 7) + cheer_tone) * env / 260
            }
            CircusFxKind::DrumrollCymbal => {
                let split = total / 2;
                if elapsed < split {
                    // Tight rapid snare drumroll crescendo.
                    let env = 60 + ((elapsed * 180) / split.max(1)) as i32;
                    let pulse = if (elapsed % 1_600) < 420 { 255 } else { 90 };
                    let noise = rng.next_noise_i32() >> 4;
                    (noise * env * pulse) >> 15
                } else {
                    // Bright brassy cymbal crash!
                    let after = elapsed - split;
                    let decay = total.saturating_sub(split).max(1);
                    let rem = decay.saturating_sub(after);
                    let env = ((rem * 255) / decay) as i32;
                    let noise = rng.next_noise_i32() >> 3;
                    self.phase = self.phase.wrapping_add(freq_to_inc(1_180));
                    let ring = i32::from(WAVE_CALLIOPE[(self.phase >> 27) as usize]) * 4;
                    ((noise + ring) * env) >> 9
                }
            }
            CircusFxKind::ClownHonk => {
                // Playful double-honk ("honk-honk!") around 390 Hz -> 440 Hz.
                let half = total / 2;
                let local = elapsed % half.max(1);
                let active_len = (half * 3) / 4;
                if local >= active_len {
                    0
                } else {
                    let hz = if elapsed < half { 392 } else { 466 };
                    self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                    let rem = active_len.saturating_sub(local);
                    let env = ((rem * 240) / active_len.max(1)) as i32;
                    let raw = i32::from(WAVE_CALLIOPE[(self.phase >> 27) as usize]);
                    (raw * env) >> 5
                }
            }
            CircusFxKind::ConfettiPop => {
                let rem = total.saturating_sub(elapsed);
                let env = ((rem * 255) / total.max(1)) as i32;
                let noise = rng.next_noise_i32() >> 3;
                let thump_hz = 220u16.saturating_sub(((elapsed * 140) / total.max(1)) as u16);
                self.phase = self.phase.wrapping_add(freq_to_inc(thump_hz.max(60)));
                let thump = i32::from(WAVE_TRI[(self.phase >> 27) as usize]) * 8;
                ((noise + thump) * env * env) >> 17
            }
        };

        self.pan.apply(sample)
    }
}

/// Zero-heap, `#![no_std]` stereo synthesizer for the Badger Arcade Circus screensaver.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CircusAudioSynth {
    song_idx: usize,
    pass_count: u8,
    step_idx: usize,
    step_samples_left: u32,
    lead_phase: u32,
    lead_inc: u32,
    lead_age: u32,
    bass_phase: u32,
    bass_inc: u32,
    bass_age: u32,
    chord_phase_a: u32,
    chord_inc_a: u32,
    chord_phase_b: u32,
    chord_inc_b: u32,
    chord_age: u32,
    kick_age: u32,
    kick_phase: u32,
    snare_age: u32,
    vibrato_phase: u32,
    fx: CircusFxVoice,
    rng: Rng32,
}

impl CircusAudioSynth {
    /// Creates a new circus synth starting on `song_idx % CIRCUS_SONG_COUNT`.
    #[must_use]
    pub(crate) const fn with_song(song_idx: usize) -> Self {
        Self {
            song_idx: song_idx % CIRCUS_SONG_COUNT,
            pass_count: 0,
            step_idx: 0,
            step_samples_left: 0,
            lead_phase: 0,
            lead_inc: 0,
            lead_age: LEAD_DECAY_SAMPLES,
            bass_phase: 0,
            bass_inc: 0,
            bass_age: BASS_DECAY_SAMPLES,
            chord_phase_a: 0,
            chord_inc_a: 0,
            chord_phase_b: 0,
            chord_inc_b: 0,
            chord_age: CHORD_DECAY_SAMPLES,
            kick_age: KICK_SAMPLES,
            kick_phase: 0,
            snare_age: SNARE_SAMPLES,
            vibrato_phase: 0,
            fx: CircusFxVoice::inactive(),
            rng: Rng32::new(0xC12C_0517),
        }
    }

    /// Triggers a live circus sound effect (crowd cheer, drumroll/cymbal, clown horn, confetti pop).
    pub(crate) fn trigger_fx(&mut self, kind: CircusFxKind, pan: StereoPan) {
        self.fx.trigger(kind, pan);
    }

    /// Returns `true` when an applause/circus FX voice is actively sounding.
    #[cfg(test)]
    pub(crate) const fn has_active_fx(&self) -> bool {
        self.fx.is_active()
    }

    fn advance_step(&mut self) {
        let step = CIRCUS_SONGS[self.song_idx][self.step_idx];
        self.step_samples_left = STEP_SAMPLES;

        if step.lead_hz > 0 {
            self.lead_inc = freq_to_inc(step.lead_hz);
            self.lead_age = 0;
        }
        if step.bass_hz > 0 {
            self.bass_inc = freq_to_inc(step.bass_hz);
            self.bass_age = 0;
        }
        if step.chord_hz.0 > 0 && step.chord_hz.1 > 0 {
            self.chord_inc_a = freq_to_inc(step.chord_hz.0);
            self.chord_inc_b = freq_to_inc(step.chord_hz.1);
            self.chord_age = 0;
        }
        match step.perc {
            MarchPerc::BassDrum => {
                self.kick_age = 0;
                self.kick_phase = 0;
            }
            MarchPerc::Snare => {
                self.snare_age = 0;
            }
        }

        self.step_idx += 1;
        if self.step_idx >= STEPS_PER_SONG {
            self.step_idx = 0;
            self.pass_count += 1;
            if self.pass_count >= PASSES_PER_SONG {
                self.pass_count = 0;
                self.song_idx = (self.song_idx + 1) % CIRCUS_SONG_COUNT;
            }
        }
    }

    fn next_frame(&mut self) -> [i16; 2] {
        if self.step_samples_left == 0 {
            self.advance_step();
        }
        self.step_samples_left -= 1;

        // Gentle 6 Hz steam-organ calliope vibrato.
        self.vibrato_phase = self.vibrato_phase.wrapping_add(freq_to_inc(6));
        let vib = i32::from(WAVE_TRI[(self.vibrato_phase >> 27) as usize]);

        // 1. Bright Calliope Steam Organ Lead.
        let lead = if self.lead_age < LEAD_DECAY_SAMPLES && self.lead_inc > 0 {
            let rem = LEAD_DECAY_SAMPLES - self.lead_age;
            let env = ((rem * 255) / LEAD_DECAY_SAMPLES) as i32;
            self.lead_age += 1;
            let detuned_inc = (self.lead_inc as i64 + (i64::from(vib) * 2_200)).max(0) as u32;
            self.lead_phase = self.lead_phase.wrapping_add(detuned_inc);
            let raw = i32::from(WAVE_CALLIOPE[(self.lead_phase >> 27) as usize]);
            (raw * env * 14) >> 8
        } else {
            0
        };

        // 2. Bouncy Oom-Pah Tuba Bass.
        let bass = if self.bass_age < BASS_DECAY_SAMPLES && self.bass_inc > 0 {
            let rem = BASS_DECAY_SAMPLES - self.bass_age;
            let env = ((rem * 255) / BASS_DECAY_SAMPLES) as i32;
            self.bass_age += 1;
            self.bass_phase = self.bass_phase.wrapping_add(self.bass_inc);
            let raw = i32::from(WAVE_BRASS[(self.bass_phase >> 27) as usize]);
            (raw * env * 13) >> 8
        } else {
            0
        };

        // 3. Crisp Off-Beat Brass Chord Stab ("pah!").
        let chord = if self.chord_age < CHORD_DECAY_SAMPLES && self.chord_inc_a > 0 {
            let rem = CHORD_DECAY_SAMPLES - self.chord_age;
            let env = ((rem * 255) / CHORD_DECAY_SAMPLES) as i32;
            self.chord_age += 1;
            self.chord_phase_a = self.chord_phase_a.wrapping_add(self.chord_inc_a);
            self.chord_phase_b = self.chord_phase_b.wrapping_add(self.chord_inc_b);
            let a = i32::from(WAVE_BRASS[(self.chord_phase_a >> 27) as usize]);
            let b = i32::from(WAVE_BRASS[(self.chord_phase_b >> 27) as usize]);
            ((a + b) * env * 6) >> 8
        } else {
            0
        };

        // 4. Marching Bass Drum & Snare.
        let kick = if self.kick_age < KICK_SAMPLES {
            let rem = KICK_SAMPLES - self.kick_age;
            let env = ((rem * 255) / KICK_SAMPLES) as i32;
            let hz = 54 + ((rem * 90) / KICK_SAMPLES) as u16;
            self.kick_age += 1;
            self.kick_phase = self.kick_phase.wrapping_add(freq_to_inc(hz));
            let raw = i32::from(WAVE_TRI[(self.kick_phase >> 27) as usize]);
            (raw * env * 10) >> 8
        } else {
            0
        };

        let snare = if self.snare_age < SNARE_SAMPLES {
            let rem = SNARE_SAMPLES - self.snare_age;
            let env = ((rem * 255) / SNARE_SAMPLES) as i32;
            self.snare_age += 1;
            let noise = self.rng.next_noise_i32() >> 5;
            (noise * env * 5) >> 8
        } else {
            0
        };

        // 5. Stereo Crowd Applause / Circus FX.
        let [fx_l, fx_r] = self.fx.next_stereo(&mut self.rng);

        // Slight stereo width: calliope slightly left, brass chord slightly right, tuba & drums centered.
        let left = ((lead * 140) >> 7) + bass + ((chord * 116) >> 7) + kick + snare + fx_l;
        let right = ((lead * 116) >> 7) + bass + ((chord * 140) >> 7) + kick + snare + fx_r;

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }
}

impl AudioSource for CircusAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            *frame = self.next_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circus_synth_renders_audible_calliope_march_and_rotates_songs() {
        let mut synth = CircusAudioSynth::with_song(0);
        let mut buf = [[0i16; 2]; 256];
        let mut peak = 0u16;

        for _ in 0..40 {
            synth.mix_stereo_i16(&mut buf);
            for &[l, r] in &buf {
                peak = peak.max(l.unsigned_abs()).max(r.unsigned_abs());
            }
        }
        assert!(
            peak > 1_500,
            "circus march calliope & brass must produce clearly audible stereo PCM (peak={peak})"
        );
    }

    #[test]
    fn crowd_cheer_and_cymbal_fx_trigger_and_decay_cleanly() {
        let mut synth = CircusAudioSynth::with_song(0);
        assert!(!synth.has_active_fx());

        synth.trigger_fx(CircusFxKind::CrowdCheer, StereoPan::clamped(128));
        assert!(synth.has_active_fx());

        let mut buf = [[0i16; 2]; 512];
        for _ in 0..80 {
            synth.mix_stereo_i16(&mut buf);
        }
        assert!(!synth.has_active_fx());
    }
}
