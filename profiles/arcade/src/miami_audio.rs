//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap relaxing Miami sunset chillwave &
//! ocean-waves synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Miami Convertible
//! screensaver.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of dreamy sunset chillwave chord progressions that rotate gently over time.
pub(crate) const MIAMI_PROGRESSION_COUNT: usize = 3;

/// Number of chords per progression (4 bars).
const CHORDS_PER_PROGRESSION: usize = 4;

/// Number of mellow arpeggio sub-steps per chord (`4` gentle beats per chord).
const ARPS_PER_CHORD: usize = 4;

/// Duration of one mellow arpeggio step (~420 ms ≈ 71 BPM chillwave groove).
const ARP_STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 42) / 100;

/// Duration of one gentle electric-piano bell note decay (~380 ms).
const BELL_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 38) / 100;

/// Duration of one soft ocean-splash accent (~420 ms) when dolphins leap in the background.
const SPLASH_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 42) / 100;

/// 32-entry mellow triangle wave table (`-96..=96`) adding subtle analog warmth to the pad voices.
const WAVE_WARM: [i16; 32] = [
    0, 12, 24, 36, 48, 60, 72, 84, 96, 84, 72, 60, 48, 36, 24, 12, 0, -12, -24, -36, -48, -60, -72,
    -84, -96, -84, -72, -60, -48, -36, -24, -12,
];

/// One dreamy chillwave harmony chord with warm bass root, 3-voice lush pad, and 4 bell notes.
#[derive(Clone, Copy)]
struct ChillChord {
    bass_hz: u16,
    pad_hz: [u16; 3],
    arp_hz: [u16; ARPS_PER_CHORD],
}

impl ChillChord {
    const fn new(bass_hz: u16, pad_hz: [u16; 3], arp_hz: [u16; ARPS_PER_CHORD]) -> Self {
        Self {
            bass_hz,
            pad_hz,
            arp_hz,
        }
    }
}

/// Three rotating Miami sunset lounge progressions (major-7th / add9 / minor-9th voicings):
/// 0. Ocean Drive Dusk (`Fmaj7 -> Em7 -> Dm9 -> Cmaj7`)
/// 1. Biscayne Breeze (`Am9 -> Fmaj7 -> Cmaj7 -> G6`)
/// 2. Coral Horizon (`Dm9 -> G13 -> Cmaj7 -> Am7`)
const MIAMI_PROGRESSIONS: [[ChillChord; CHORDS_PER_PROGRESSION]; MIAMI_PROGRESSION_COUNT] = [
    [
        ChillChord::new(87, [175, 220, 262], [330, 392, 440, 523]),
        ChillChord::new(82, [165, 196, 247], [294, 330, 392, 494]),
        ChillChord::new(73, [147, 175, 220], [262, 330, 349, 440]),
        ChillChord::new(65, [131, 165, 196], [247, 330, 392, 494]),
    ],
    [
        ChillChord::new(110, [220, 262, 330], [392, 494, 523, 659]),
        ChillChord::new(87, [175, 220, 262], [330, 440, 523, 440]),
        ChillChord::new(65, [131, 165, 196], [247, 330, 392, 494]),
        ChillChord::new(98, [196, 247, 294], [330, 392, 494, 392]),
    ],
    [
        ChillChord::new(73, [147, 175, 220], [330, 349, 440, 523]),
        ChillChord::new(98, [196, 247, 330], [392, 440, 494, 587]),
        ChillChord::new(65, [131, 165, 247], [330, 392, 494, 659]),
        ChillChord::new(110, [220, 262, 330], [392, 440, 523, 392]),
    ],
];

/// Gentle Rhodes / electric-piano bell voice with soft attack, quadratic decay, and stereo pan.
#[derive(Clone, Copy, Debug)]
struct BellVoice {
    phase: u32,
    harm_phase: u32,
    elapsed: u32,
    hz: u16,
    pan: StereoPan,
}

impl BellVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            harm_phase: 0,
            elapsed: BELL_DECAY_SAMPLES,
            hz: 330,
            pan: StereoPan::clamped(128),
        }
    }

    const fn strike(hz: u16, pan: StereoPan) -> Self {
        Self {
            phase: 0,
            harm_phase: 0,
            elapsed: 0,
            hz,
            pan,
        }
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= BELL_DECAY_SAMPLES {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        self.harm_phase = self
            .harm_phase
            .wrapping_add(freq_to_inc(self.hz.saturating_mul(2)));

        let attack_len = BELL_DECAY_SAMPLES / 16;
        let env = if t < attack_len {
            (t * 256) / attack_len.max(1)
        } else {
            let rem = BELL_DECAY_SAMPLES - t;
            let span = BELL_DECAY_SAMPLES - attack_len;
            ((rem * rem) / span.max(1)) * 256 / span.max(1)
        };

        let fund = i32::from(WAVE_TRI[(self.phase >> 27) as usize]);
        let harm = i32::from(WAVE_TRI[(self.harm_phase >> 27) as usize]) >> 2;
        let mono = ((fund + harm) * (env as i32) * 14) >> 8;
        self.pan.apply(mono)
    }
}

/// Gentle breathing Atlantic ocean surf ambience (~6.6 second wave swell LFO).
#[derive(Clone, Copy, Debug)]
struct OceanSurf {
    lfo_phase: u32,
    lp_l: i32,
    lp_r: i32,
}

impl OceanSurf {
    const fn new() -> Self {
        Self {
            lfo_phase: 0,
            lp_l: 0,
            lp_r: 0,
        }
    }

    fn next_stereo(&mut self, noise_l: i32, noise_r: i32) -> [i32; 2] {
        self.lp_l = (self.lp_l * 31 + noise_l) >> 5;
        self.lp_r = (self.lp_r * 31 + noise_r) >> 5;
        // Increment ~0.15 Hz at 48 kHz -> ~6.6 s per full wave cycle.
        self.lfo_phase = self.lfo_phase.wrapping_add(13_421);
        let lfo_wave = i32::from(WAVE_TRI[(self.lfo_phase >> 27) as usize]);
        // Map -127..=127 to 48..=192 for soft continuous ocean surf breathing.
        let surf_gain = 120 + ((lfo_wave * 72) >> 7);
        [
            ((self.lp_l >> 3) * surf_gain) >> 8,
            ((self.lp_r >> 3) * surf_gain) >> 8,
        ]
    }
}

/// Soft stereo-panned ocean splash voice triggered gently when dolphins leap in the sunset surf.
#[derive(Clone, Copy, Debug)]
struct OceanSplashVoice {
    elapsed: u32,
    total: u32,
    pan: StereoPan,
    lp_state: i32,
}

impl OceanSplashVoice {
    const fn start(pan: StereoPan) -> Self {
        Self {
            elapsed: 0,
            total: SPLASH_TOTAL_SAMPLES,
            pan,
            lp_state: 0,
        }
    }

    fn next_stereo(&mut self, noise: i32) -> Option<[i32; 2]> {
        if self.elapsed >= self.total {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;

        let env = if t < self.total / 5 {
            (t * 256) / (self.total / 5).max(1)
        } else {
            let rem = self.total - t;
            let span = (self.total * 4) / 5;
            (rem * 256) / span.max(1)
        };

        self.lp_state = (self.lp_state * 11 + noise * 5) >> 4;
        let mono = ((self.lp_state >> 5) * (env as i32)) >> 8;
        Some(self.pan.apply(mono))
    }
}

/// Zero-heap relaxing Miami sunset chillwave, electric-piano, and ocean-surf synthesizer
/// (`48 kHz` stereo).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MiamiAudioSynth {
    progression_index: usize,
    chord_index: usize,
    arp_index: usize,
    step_remaining: u32,
    pad_phases_l: [u32; 3],
    pad_phases_r: [u32; 3],
    bass_phase: u32,
    bell: BellVoice,
    surf: OceanSurf,
    noise_rng: Rng32,
    splash: Option<OceanSplashVoice>,
}

impl MiamiAudioSynth {
    /// Code-free primary constructor starting on `initial_progression` with gentle ocean ambience.
    #[must_use]
    pub(crate) const fn with_progression(initial_progression: usize) -> Self {
        Self {
            progression_index: initial_progression % MIAMI_PROGRESSION_COUNT,
            chord_index: 0,
            arp_index: 0,
            step_remaining: 0,
            pad_phases_l: [0; 3],
            pad_phases_r: [0; 3],
            bass_phase: 0,
            bell: BellVoice::silent(),
            surf: OceanSurf::new(),
            noise_rng: Rng32::new(0x305F_A19E),
            splash: None,
        }
    }

    /// Triggers a soft, relaxing stereo-panned ocean splash accent.
    pub(crate) fn trigger_ocean_splash(&mut self, pan: StereoPan) {
        self.splash = Some(OceanSplashVoice::start(pan));
    }

    fn advance_step(&mut self) {
        let chord = MIAMI_PROGRESSIONS[self.progression_index][self.chord_index];
        self.step_remaining = ARP_STEP_SAMPLES;
        let pan = if (self.arp_index & 1) == 1 {
            StereoPan::clamped(184)
        } else {
            StereoPan::clamped(72)
        };
        self.bell = BellVoice::strike(chord.arp_hz[self.arp_index], pan);
    }

    fn mix_pad_and_bass(&mut self, chord: ChillChord) -> [i32; 2] {
        let mut left = 0i32;
        let mut right = 0i32;
        for idx in 0..3 {
            let inc_l = freq_to_inc(chord.pad_hz[idx]);
            // Subtle +0.4% stereo chorus detune on the right channel.
            let inc_r = inc_l.wrapping_add(inc_l >> 8);
            self.pad_phases_l[idx] = self.pad_phases_l[idx].wrapping_add(inc_l);
            self.pad_phases_r[idx] = self.pad_phases_r[idx].wrapping_add(inc_r);
            left += i32::from(WAVE_WARM[(self.pad_phases_l[idx] >> 27) as usize]) * 11;
            right += i32::from(WAVE_WARM[(self.pad_phases_r[idx] >> 27) as usize]) * 11;
        }
        self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(chord.bass_hz));
        let bass = i32::from(WAVE_TRI[(self.bass_phase >> 27) as usize]) * 18;
        [left + bass, right + bass]
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        if self.step_remaining == 0 {
            self.advance_step();
        }
        let chord = MIAMI_PROGRESSIONS[self.progression_index][self.chord_index];
        self.step_remaining -= 1;

        let [mut left, mut right] = self.mix_pad_and_bass(chord);
        let [bl, br] = self.bell.next_stereo();
        let noise_l = self.noise_rng.next_noise_i32();
        let noise_r = self.noise_rng.next_noise_i32();
        let [sl, sr] = self.surf.next_stereo(noise_l, noise_r);
        left += bl + sl;
        right += br + sr;

        if let Some(mut splash) = self.splash {
            if let Some([spl, spr]) = splash.next_stereo(noise_l) {
                left += spl;
                right += spr;
                self.splash = Some(splash);
            } else {
                self.splash = None;
            }
        }

        if self.step_remaining == 0 {
            self.arp_index += 1;
            if self.arp_index >= ARPS_PER_CHORD {
                self.arp_index = 0;
                self.chord_index += 1;
                if self.chord_index >= CHORDS_PER_PROGRESSION {
                    self.chord_index = 0;
                    self.progression_index = (self.progression_index + 1) % MIAMI_PROGRESSION_COUNT;
                }
            }
        }

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }
}

impl AudioSource for MiamiAudioSynth {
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
    fn rotates_through_all_three_miami_chillwave_progressions() {
        let mut synth = MiamiAudioSynth::with_progression(0);
        let mut seen = [false; MIAMI_PROGRESSION_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 26) / chunk.len();
        for _ in 0..chunks {
            seen[synth.progression_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }
        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {MIAMI_PROGRESSION_COUNT} Miami sunset progressions"
        );
    }

    #[test]
    fn produces_gentle_non_clipping_stereo_audio_with_splash_accent() {
        let mut synth = MiamiAudioSynth::with_progression(0);
        synth.trigger_ocean_splash(StereoPan::clamped(220));

        let mut buf = [[0i16; 2]; 2_048];
        synth.mix_stereo_i16(&mut buf);

        let peak = buf
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_000,
            "relaxing sunset audio must be clearly audible"
        );
        assert!(
            peak < 24_000,
            "relaxing sunset audio should stay smooth and non-clipping (peak={peak})"
        );
    }
}
