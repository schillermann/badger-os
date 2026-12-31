//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap retro disco music & New Year's Eve
//! firework bang synthesizer (`48 kHz` stereo PCM) for the Badger Arcade idle screensaver.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::{Rng32, VIRTUAL_WIDTH};

/// Number of distinct retro disco grooves that rotate automatically while the screensaver runs.
pub(crate) const DISCO_TRACK_COUNT: usize = 4;

/// Number of 8th-note steps per disco pattern bar loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Number of pattern repetitions before rotating to the next disco groove (`2` = 4 bars per track).
const REPEATS_PER_TRACK: u8 = 2;

/// Number of concurrent polyphonic firework bang voices.
const MAX_BANG_VOICES: usize = 4;

/// Total duration of one firework explosion bang (~480 ms at `48 kHz`).
const BANG_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 48) / 100;

/// Sharp crack/transient phase of a firework bang (~22 ms).
const BANG_CRACK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 22) / 1000;

/// Sub-bass boom phase of a firework bang (~150 ms).
const BANG_BOOM_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 15) / 100;

/// Kick drum duration (~110 ms).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 11) / 100;

/// Hi-hat / clap percussion duration (~55 ms).
const HAT_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 55) / 1000;

/// 32-entry retro 25% pulse wave table for funky disco leads (range `-96..=96`).
const WAVE_PULSE: [i16; 32] = [
    96, 96, 96, 96, 96, 96, 96, 96, -32, -32, -32, -32, -32, -32, -32, -32, -32, -32, -32, -32,
    -32, -32, -32, -32, -32, -32, -32, -32, -32, -32, -32, -32,
];

/// 32-entry smooth sine-like wave table shared across screensaver synths (`-127..=127`).
pub(crate) const WAVE_TRI: [i16; 32] = [
    0, 24, 48, 70, 90, 106, 118, 125, 127, 125, 118, 106, 90, 70, 48, 24, 0, -24, -48, -70, -90,
    -106, -118, -125, -127, -125, -118, -106, -90, -70, -48, -24,
];

/// Percussion accent triggered on a disco step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Perc {
    None,
    Hat,
    Clap,
}

impl Perc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::Hat => 6,
            Self::Clap => 11,
        }
    }
}

/// Single step of a disco groove pattern.
#[derive(Clone, Copy)]
struct DiscoStep {
    lead_hz: u16,
    bass_hz: u16,
    kick: bool,
    perc: Perc,
}

impl DiscoStep {
    const fn new(lead_hz: u16, bass_hz: u16, kick: bool, perc: Perc) -> Self {
        Self {
            lead_hz,
            bass_hz,
            kick,
            perc,
        }
    }
}

/// Definition of one rotating retro disco track.
struct DiscoTrack {
    step_samples: u32,
    steps: [DiscoStep; PATTERN_STEPS],
}

/// Four distinct 70s/80s retro disco grooves that alternate automatically:
/// 0. Saturday Night Funk (A minor, ~120 BPM)
/// 1. Neon Boogie (C minor, ~125 BPM)
/// 2. Midnight Groove (E minor, ~118 BPM)
/// 3. New Year's Fever (G minor / Bb festive lift, ~127 BPM)
const DISCO_TRACKS: [DiscoTrack; DISCO_TRACK_COUNT] = [
    DiscoTrack {
        step_samples: AUDIO_SAMPLE_RATE_HZ / 4,
        steps: [
            DiscoStep::new(440, 110, true, Perc::None),
            DiscoStep::new(0, 220, false, Perc::Hat),
            DiscoStep::new(523, 110, true, Perc::Clap),
            DiscoStep::new(587, 220, false, Perc::Hat),
            DiscoStep::new(659, 131, true, Perc::None),
            DiscoStep::new(587, 262, false, Perc::Hat),
            DiscoStep::new(523, 131, true, Perc::Clap),
            DiscoStep::new(440, 262, false, Perc::Hat),
            DiscoStep::new(392, 98, true, Perc::None),
            DiscoStep::new(440, 196, false, Perc::Hat),
            DiscoStep::new(523, 98, true, Perc::Clap),
            DiscoStep::new(0, 196, false, Perc::Hat),
            DiscoStep::new(587, 147, true, Perc::None),
            DiscoStep::new(659, 294, false, Perc::Hat),
            DiscoStep::new(784, 165, true, Perc::Clap),
            DiscoStep::new(659, 330, false, Perc::Hat),
        ],
    },
    DiscoTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 24) / 100,
        steps: [
            DiscoStep::new(523, 131, true, Perc::None),
            DiscoStep::new(622, 262, false, Perc::Hat),
            DiscoStep::new(784, 131, true, Perc::Clap),
            DiscoStep::new(622, 262, false, Perc::Hat),
            DiscoStep::new(698, 175, true, Perc::None),
            DiscoStep::new(0, 349, false, Perc::Hat),
            DiscoStep::new(784, 175, true, Perc::Clap),
            DiscoStep::new(932, 349, false, Perc::Hat),
            DiscoStep::new(1047, 156, true, Perc::None),
            DiscoStep::new(932, 311, false, Perc::Hat),
            DiscoStep::new(784, 156, true, Perc::Clap),
            DiscoStep::new(622, 311, false, Perc::Hat),
            DiscoStep::new(698, 196, true, Perc::None),
            DiscoStep::new(784, 392, false, Perc::Hat),
            DiscoStep::new(622, 196, true, Perc::Clap),
            DiscoStep::new(587, 392, false, Perc::Hat),
        ],
    },
    DiscoTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 255) / 1000,
        steps: [
            DiscoStep::new(659, 82, true, Perc::None),
            DiscoStep::new(0, 165, false, Perc::Hat),
            DiscoStep::new(784, 82, true, Perc::Clap),
            DiscoStep::new(659, 165, false, Perc::Hat),
            DiscoStep::new(587, 98, true, Perc::None),
            DiscoStep::new(659, 196, false, Perc::Hat),
            DiscoStep::new(494, 98, true, Perc::Clap),
            DiscoStep::new(0, 196, false, Perc::Hat),
            DiscoStep::new(523, 110, true, Perc::None),
            DiscoStep::new(587, 220, false, Perc::Hat),
            DiscoStep::new(659, 110, true, Perc::Clap),
            DiscoStep::new(784, 220, false, Perc::Hat),
            DiscoStep::new(988, 123, true, Perc::None),
            DiscoStep::new(784, 247, false, Perc::Hat),
            DiscoStep::new(740, 123, true, Perc::Clap),
            DiscoStep::new(659, 247, false, Perc::Hat),
        ],
    },
    DiscoTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 235) / 1000,
        steps: [
            DiscoStep::new(784, 98, true, Perc::None),
            DiscoStep::new(880, 196, false, Perc::Hat),
            DiscoStep::new(932, 98, true, Perc::Clap),
            DiscoStep::new(784, 196, false, Perc::Hat),
            DiscoStep::new(1047, 117, true, Perc::None),
            DiscoStep::new(932, 233, false, Perc::Hat),
            DiscoStep::new(880, 117, true, Perc::Clap),
            DiscoStep::new(784, 233, false, Perc::Hat),
            DiscoStep::new(698, 131, true, Perc::None),
            DiscoStep::new(784, 262, false, Perc::Hat),
            DiscoStep::new(932, 131, true, Perc::Clap),
            DiscoStep::new(1047, 262, false, Perc::Hat),
            DiscoStep::new(1175, 147, true, Perc::None),
            DiscoStep::new(1047, 294, false, Perc::Hat),
            DiscoStep::new(932, 147, true, Perc::Clap),
            DiscoStep::new(880, 294, false, Perc::Hat),
        ],
    },
];

/// Converts frequency in Hz into a 32-bit phase accumulator increment at [`AUDIO_SAMPLE_RATE_HZ`].
#[inline]
pub(crate) const fn freq_to_inc(hz: u16) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}

/// Immutable stereo pan position in `0..=256` (`0` = left, `128` = center, `256` = right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StereoPan(u16);

impl StereoPan {
    /// Clamps a raw `0..=256` pan value into the valid stereo range.
    #[inline]
    pub(crate) const fn clamped(raw: u16) -> Self {
        Self(if raw > 256 { 256 } else { raw })
    }

    /// Maps a virtual screen `x` coordinate (`0..VIRTUAL_WIDTH`) into stereo pan space.
    #[inline]
    pub(crate) const fn from_virtual_x(x: i32) -> Self {
        let clamped_x = if x < 0 {
            0
        } else if x > VIRTUAL_WIDTH as i32 {
            VIRTUAL_WIDTH as i32
        } else {
            x
        };
        Self::clamped(((clamped_x * 256) / (VIRTUAL_WIDTH as i32)) as u16)
    }

    /// Pans a mono sample into a balanced `[left, right]` stereo pair.
    #[inline]
    pub(crate) const fn apply(self, mono: i32) -> [i32; 2] {
        let right_gain = 96 + (self.0 >> 1) as i32;
        let left_gain = 224 - (self.0 >> 1) as i32;
        [(mono * left_gain) >> 8, (mono * right_gain) >> 8]
    }
}

/// One polyphonic New Year's Eve firework explosion bang voice with stereo pan.
#[derive(Clone, Copy, Debug)]
struct FireworkBangVoice {
    elapsed: u32,
    total: u32,
    boom_phase: u32,
    pan: StereoPan,
    /// Base boom pitch offset so each rocket sounds slightly unique (`120..=164 Hz`).
    start_hz: u16,
    /// Low-pass filter state for warm explosion rumble.
    lp_state: i32,
}

impl FireworkBangVoice {
    const fn start(pan: StereoPan, variant: u8) -> Self {
        let start_hz = 120 + ((variant as u16 % 5) * 11);
        Self {
            elapsed: 0,
            total: BANG_TOTAL_SAMPLES,
            boom_phase: 0,
            pan,
            start_hz,
            lp_state: 0,
        }
    }

    fn next_stereo(&mut self, noise: i32) -> Option<[i32; 2]> {
        if self.elapsed >= self.total {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;

        let mut mono: i32 = 0;

        // 1. Sharp initial firework crack/snap (0..22 ms).
        if t < BANG_CRACK_SAMPLES {
            let env = ((BANG_CRACK_SAMPLES - t) * 256) / BANG_CRACK_SAMPLES;
            mono += (noise * env as i32) >> 10;
        }

        // 2. Deep downward-sweeping sub-bass boom (0..150 ms).
        if t < BANG_BOOM_SAMPLES {
            let rem = BANG_BOOM_SAMPLES - t;
            let hz = 40 + ((u32::from(self.start_hz) * rem) / BANG_BOOM_SAMPLES) as u16;
            self.boom_phase = self.boom_phase.wrapping_add(freq_to_inc(hz));
            let wave = i32::from(WAVE_TRI[(self.boom_phase >> 27) as usize]);
            let env = (rem * 256) / BANG_BOOM_SAMPLES;
            mono += (wave * env as i32 * 52) >> 8;
        }

        // 3. Low-pass filtered explosion rumble & festive crackle tail (0..480 ms).
        self.lp_state = (self.lp_state * 7 + noise) >> 3;
        let rem_total = self.total - t;
        let tail_env = (rem_total * rem_total) / (self.total / 4).max(1);
        let tail_env_clamped = tail_env.min(self.total);
        let rumble = ((self.lp_state >> 3) * (tail_env_clamped as i32)) / (self.total as i32);
        mono += rumble;

        // Sparse high-frequency glitter crackles during the middle/late tail.
        if t > BANG_CRACK_SAMPLES && (t & 0x3FF) < 28 && (noise & 0xFF) > 180 {
            mono += (noise * (rem_total as i32)) / ((self.total as i32) * 10);
        }

        Some(self.pan.apply(mono))
    }
}

/// Zero-heap retro disco music + polyphonic firework explosion synthesizer (`48 kHz` stereo).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DiscoAudioSynth {
    track_index: usize,
    step_index: usize,
    pattern_repeat: u8,
    step_remaining: u32,
    lead_phase: u32,
    bass_phase: u32,
    kick_phase: u32,
    kick_remaining: u32,
    perc_kind: Perc,
    perc_remaining: u32,
    noise_rng: Rng32,
    bangs: [Option<FireworkBangVoice>; MAX_BANG_VOICES],
}

impl DiscoAudioSynth {
    /// Code-free primary constructor starting on `initial_track` with silent bang slots.
    #[must_use]
    pub(crate) const fn with_track(initial_track: usize) -> Self {
        Self {
            track_index: initial_track % DISCO_TRACK_COUNT,
            step_index: 0,
            pattern_repeat: 0,
            step_remaining: 0,
            lead_phase: 0,
            bass_phase: 0,
            kick_phase: 0,
            kick_remaining: 0,
            perc_kind: Perc::None,
            perc_remaining: 0,
            noise_rng: Rng32::new(0xACE1_2026),
            bangs: [None; MAX_BANG_VOICES],
        }
    }

    /// Secondary constructor starting on Track 0.
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self::with_track(0)
    }

    /// Triggers a stereo-panned New Year's Eve firework explosion bang.
    pub(crate) fn trigger_firework_bang(&mut self, pan: StereoPan, variant: u8) {
        let voice = FireworkBangVoice::start(pan, variant);
        for slot in &mut self.bangs {
            if slot.is_none() {
                *slot = Some(voice);
                return;
            }
        }
        // Voice steal the oldest playing bang if all 4 slots are busy.
        let mut oldest_idx = 0;
        let mut oldest_elapsed = 0u32;
        for (idx, slot) in self.bangs.iter().enumerate() {
            if let Some(active) = slot {
                if active.elapsed >= oldest_elapsed {
                    oldest_elapsed = active.elapsed;
                    oldest_idx = idx;
                }
            }
        }
        self.bangs[oldest_idx] = Some(voice);
    }

    #[cfg(test)]
    pub(crate) fn has_active_bang(&self) -> bool {
        self.bangs.iter().any(Option::is_some)
    }

    fn advance_step(&mut self) {
        let track = &DISCO_TRACKS[self.track_index];
        let step = track.steps[self.step_index];
        self.step_remaining = track.step_samples;
        if step.kick {
            self.kick_remaining = KICK_SAMPLES;
            self.kick_phase = 0;
        }
        if step.perc != Perc::None {
            self.perc_kind = step.perc;
            self.perc_remaining = HAT_SAMPLES;
        }
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        if self.step_remaining == 0 {
            self.advance_step();
        }
        let track = &DISCO_TRACKS[self.track_index];
        let step = track.steps[self.step_index];
        let step_len = track.step_samples;
        self.step_remaining -= 1;

        let noise = self.noise_rng.next_noise_i32();
        let mut disco_mix: i32 = 0;

        if step.lead_hz > 0 && self.step_remaining > step_len / 5 {
            self.lead_phase = self.lead_phase.wrapping_add(freq_to_inc(step.lead_hz));
            disco_mix += i32::from(WAVE_PULSE[(self.lead_phase >> 27) as usize]) * 20;
        }
        if step.bass_hz > 0 && self.step_remaining > step_len / 8 {
            self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(step.bass_hz));
            disco_mix += i32::from(WAVE_TRI[(self.bass_phase >> 27) as usize]) * 24;
        }
        if self.kick_remaining > 0 {
            let rem = self.kick_remaining;
            self.kick_remaining -= 1;
            let hz = 48 + ((92 * rem) / KICK_SAMPLES) as u16;
            self.kick_phase = self.kick_phase.wrapping_add(freq_to_inc(hz));
            let env = (rem * 256) / KICK_SAMPLES;
            let wave = i32::from(WAVE_TRI[(self.kick_phase >> 27) as usize]);
            disco_mix += (wave * env as i32 * 30) >> 8;
        }
        if self.perc_remaining > 0 {
            let rem = self.perc_remaining;
            self.perc_remaining -= 1;
            let env = (rem * 256) / HAT_SAMPLES;
            disco_mix += ((noise >> 6) * env as i32 * self.perc_kind.gain()) >> 8;
        }

        if self.step_remaining == 0 {
            self.step_index += 1;
            if self.step_index >= PATTERN_STEPS {
                self.step_index = 0;
                self.pattern_repeat += 1;
                if self.pattern_repeat >= REPEATS_PER_TRACK {
                    self.pattern_repeat = 0;
                    self.track_index = (self.track_index + 1) % DISCO_TRACK_COUNT;
                }
            }
        }

        let mut left = disco_mix;
        let mut right = disco_mix;
        for slot in &mut self.bangs {
            if let Some(mut voice) = *slot {
                if let Some([bl, br]) = voice.next_stereo(noise) {
                    left += bl;
                    right += br;
                    *slot = Some(voice);
                } else {
                    *slot = None;
                }
            }
        }

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }
}

impl AudioSource for DiscoAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            *frame = self.next_stereo_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_through_all_four_disco_tracks() {
        let mut synth = DiscoAudioSynth::new();
        let mut seen = [false; DISCO_TRACK_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 36) / chunk.len();
        for _ in 0..chunks {
            seen[synth.track_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }
        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {DISCO_TRACK_COUNT} disco tracks"
        );
    }

    #[test]
    fn firework_bang_pans_stereo_and_produces_loud_transient() {
        let mut synth = DiscoAudioSynth::new();
        synth.trigger_firework_bang(StereoPan::clamped(16), 0);
        assert!(synth.has_active_bang());

        let mut buf = [[0i16; 2]; 1_024];
        synth.mix_stereo_i16(&mut buf);
        let left_energy: u64 = buf.iter().map(|&[l, _]| u64::from(l.unsigned_abs())).sum();
        let right_energy: u64 = buf.iter().map(|&[_, r]| u64::from(r.unsigned_abs())).sum();
        assert!(left_energy > right_energy);

        let peak = buf
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(peak > 2_000);
    }
}
