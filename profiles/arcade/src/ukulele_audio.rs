//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Hawaiian ukulele & tropical beach
//! synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Ukulele screensaver:
//! - 4-string re-entrant (`G4-C4-E4-A4`) nylon-string ukulele strummer with staggered down/up
//!   island strum timing (`D - D U - U D U`)
//! - Classic public-domain Hawaiian song *"Aloha ʻOe"* (Queen Liliʻuokalani, 1878) in C major
//!   with authentic Chorus & Verse fingerpicked melody and warm U-bass accompaniment
//! - Soft tropical ocean surf ambience and subtle seagull, dolphin splash, wave, and tiki accents.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of rotating sections of *"Aloha ʻOe"* (0 = Chorus, 1 = Verse).
pub(crate) const UKULELE_SONG_COUNT: usize = 2;

/// Number of bars per section of *"Aloha ʻOe"*.
const BARS_PER_SONG: usize = 8;

/// Number of eighth-note strum steps per bar (`D - D U - U D U`).
const STEPS_PER_BAR: usize = 8;

/// Number of passes per section before rotating smoothly between Chorus and Verse.
const CYCLES_PER_SONG: u8 = 1;

/// Eighth-note duration (~330 ms -> ~91 BPM warm, unhurried Hawaiian sway).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 330) / 1_000;

/// Stagger delay between adjacent ukulele strings during a strum (~11 ms).
const STRUM_STAGGER_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 11) / 1_000;

/// Ring-out duration of a plucked nylon ukulele string (~520 ms).
const STRING_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 520) / 1_000;

/// Ring-out duration of the singing fingerpicked melody voice (~620 ms).
const MELODY_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 620) / 1_000;

/// Ring-out duration of the warm acoustic U-bass voice (~640 ms).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 640) / 1_000;

/// Duration of one distant tropical seagull / ocean swell / dolphin splash accent (~480 ms).
const ISLAND_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 480) / 1_000;

/// Soft sine-like 32-entry wavetable (`-120..=120`) for warm nylon ukulele fundamental tone.
const WAVE_NYLON: [i16; 32] = [
    0, 23, 46, 67, 85, 100, 111, 118, 120, 118, 111, 100, 85, 67, 46, 23, 0, -23, -46, -67, -85,
    -100, -111, -118, -120, -118, -111, -100, -85, -67, -46, -23,
];

/// Strum direction in the classic Hawaiian island strum (`D - D U - U D U`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StrumKind {
    Rest,
    Down,
    Up,
}

/// Classic 8-step Hawaiian island strum pattern (`D - D U - U D U`).
const ISLAND_STRUM_PATTERN: [StrumKind; STEPS_PER_BAR] = [
    StrumKind::Down,
    StrumKind::Rest,
    StrumKind::Down,
    StrumKind::Up,
    StrumKind::Rest,
    StrumKind::Up,
    StrumKind::Down,
    StrumKind::Up,
];

/// One Hawaiian ukulele chord voicing with authentic 4-string re-entrant (`G4-C4-E4-A4`)
/// frequencies and warm U-bass root.
#[derive(Clone, Copy)]
struct UkuleleChord {
    strings_hz: [u16; 4],
    bass_hz: u16,
}

impl UkuleleChord {
    const fn new(strings_hz: [u16; 4], bass_hz: u16) -> Self {
        Self {
            strings_hz,
            bass_hz,
        }
    }
}

/// One 8-step bar pairing a strummed ukulele chord with an explicit eighth-note melody line
/// (`0` = hold / rest, non-zero = frequency in Hz).
#[derive(Clone, Copy)]
struct AlohaBar {
    chord: UkuleleChord,
    melody_hz: [u16; STEPS_PER_BAR],
}

impl AlohaBar {
    const fn new(chord: UkuleleChord, melody_hz: [u16; STEPS_PER_BAR]) -> Self {
        Self { chord, melody_hz }
    }
}

// Standard C-tuning soprano ukulele chord voicings (G4, C4, E4, A4):
// C  major (0-0-0-3): G4(392), C4(262), E4(330), C5(523)
// C7 dom7  (0-0-0-1): G4(392), C4(262), E4(330), Bb4(466)
// F  major (2-0-1-0): A4(440), C4(262), F4(349), A4(440)
// G7 dom7  (0-2-1-2): G4(392), D4(294), F4(349), B4(494)
const CHORD_C: UkuleleChord = UkuleleChord::new([392, 262, 330, 523], 131);
const CHORD_C7: UkuleleChord = UkuleleChord::new([392, 262, 330, 466], 131);
const CHORD_F: UkuleleChord = UkuleleChord::new([440, 262, 349, 440], 87);
const CHORD_G7: UkuleleChord = UkuleleChord::new([392, 294, 349, 494], 98);

// C-major melody pitches (Hz): C5=523, D5=587, E5=659, F5=698, G5=784, A5=880.
const C5: u16 = 523;
const D5: u16 = 587;
const E5: u16 = 659;
const F5: u16 = 698;
const G5: u16 = 784;
const A5: u16 = 880;

/// *"Aloha ʻOe"* (Queen Liliʻuokalani, 1878 — Public Domain) in C major:
/// - Section 0: Iconic Chorus (*"Aloha ʻoe, aloha ʻoe, e ke onaona noho i ka lipo..."*)
/// - Section 1: Gentle Verse (*"Haʻaheo ka ua i nā pali..."*)
const ALOHA_OE_SECTIONS: [[AlohaBar; BARS_PER_SONG]; UKULELE_SONG_COUNT] = [
    // Section 0 — Chorus: F | C | G7 | C7 | F | C | G7 | C
    [
        AlohaBar::new(CHORD_F, [A5, 0, 0, G5, F5, 0, 0, 0]),
        AlohaBar::new(CHORD_C, [G5, 0, 0, F5, E5, 0, 0, 0]),
        AlohaBar::new(CHORD_G7, [D5, 0, E5, F5, G5, 0, F5, D5]),
        AlohaBar::new(CHORD_C7, [E5, 0, 0, 0, G5, 0, C5, 0]),
        AlohaBar::new(CHORD_F, [A5, 0, 0, G5, F5, 0, 0, 0]),
        AlohaBar::new(CHORD_C, [G5, 0, 0, F5, E5, 0, 0, 0]),
        AlohaBar::new(CHORD_G7, [D5, 0, F5, 0, E5, 0, D5, 0]),
        AlohaBar::new(CHORD_C, [C5, 0, 0, 0, 0, 0, E5, G5]),
    ],
    // Section 1 — Verse: C | F | C | G7 | C | F | G7 | C7
    [
        AlohaBar::new(CHORD_C, [E5, 0, G5, 0, E5, 0, D5, C5]),
        AlohaBar::new(CHORD_F, [F5, 0, A5, 0, G5, 0, F5, 0]),
        AlohaBar::new(CHORD_C, [E5, 0, C5, 0, E5, 0, G5, 0]),
        AlohaBar::new(CHORD_G7, [D5, 0, 0, 0, E5, 0, D5, 0]),
        AlohaBar::new(CHORD_C, [E5, 0, G5, 0, E5, 0, D5, C5]),
        AlohaBar::new(CHORD_F, [F5, 0, A5, 0, G5, 0, F5, 0]),
        AlohaBar::new(CHORD_G7, [D5, 0, F5, 0, E5, 0, D5, 0]),
        AlohaBar::new(CHORD_C7, [C5, 0, 0, 0, E5, 0, G5, 0]),
    ],
];

/// Subtle ambient tropical sound effect triggered by island events or leaping dolphins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IslandFxKind {
    /// Distant warm seagull call gliding over the lagoon.
    SeagullCall,
    /// Soft frothy ocean wave washing onto the sandy beach.
    OceanWaveSwell,
    /// Gentle crackle of glowing tiki torch embers.
    TikiCrackle,
    /// Soft turquoise water splash as a dolphin leaps or dives in the lagoon.
    DolphinSplash,
}

/// One plucked nylon ukulele string with staggered strum delay and warm woody harmonic decay.
#[derive(Clone, Copy, Debug)]
struct UkuleleString {
    phase: u32,
    harm2_phase: u32,
    harm3_phase: u32,
    delay: u32,
    elapsed: u32,
    hz: u16,
    velocity: i32,
    pan: StereoPan,
}

impl UkuleleString {
    const fn silent(pan: StereoPan) -> Self {
        Self {
            phase: 0,
            harm2_phase: 0,
            harm3_phase: 0,
            delay: 0,
            elapsed: STRING_DECAY_SAMPLES,
            hz: 330,
            velocity: 0,
            pan,
        }
    }

    fn pluck(&mut self, hz: u16, delay: u32, velocity: i32) {
        self.hz = hz;
        self.delay = delay;
        self.elapsed = 0;
        self.velocity = velocity;
        self.phase = 0;
        self.harm2_phase = 0;
        self.harm3_phase = 0;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.delay > 0 {
            self.delay -= 1;
            return [0, 0];
        }
        if self.elapsed >= STRING_DECAY_SAMPLES {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;

        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        self.harm2_phase = self
            .harm2_phase
            .wrapping_add(freq_to_inc(self.hz.saturating_mul(2)));
        self.harm3_phase = self
            .harm3_phase
            .wrapping_add(freq_to_inc(self.hz.saturating_mul(3)));

        // Fast crisp nylon attack (~3 ms) followed by natural quadratic string decay.
        let attack = (AUDIO_SAMPLE_RATE_HZ * 3) / 1_000;
        let fund_env = if t < attack {
            (t * 256) / attack.max(1)
        } else {
            let rem = STRING_DECAY_SAMPLES - t;
            let span = STRING_DECAY_SAMPLES - attack;
            ((rem * rem) / span.max(1)) * 256 / span.max(1)
        };

        // Upper harmonics decay faster than fundamental for authentic warm nylon pluck.
        let bright_span = STRING_DECAY_SAMPLES / 3;
        let bright_env = if t < bright_span {
            let rem = bright_span - t;
            ((rem * rem) / bright_span.max(1)) * 256 / bright_span.max(1)
        } else {
            0
        };

        let fund = i32::from(WAVE_NYLON[(self.phase >> 27) as usize]);
        let harm2 = i32::from(WAVE_TRI[(self.harm2_phase >> 27) as usize]) >> 1;
        let harm3 = i32::from(WAVE_TRI[(self.harm3_phase >> 27) as usize]) >> 2;

        let body = (fund * (fund_env as i32)) >> 8;
        let pluck = ((harm2 + harm3) * (bright_env as i32)) >> 9;
        let mono = ((body + pluck) * self.velocity) >> 4;
        self.pan.apply(mono)
    }
}

/// Gentle high-register fingerpicked ukulele melody voice.
#[derive(Clone, Copy, Debug)]
struct MelodyVoice {
    phase: u32,
    harm_phase: u32,
    elapsed: u32,
    hz: u16,
    pan: StereoPan,
}

impl MelodyVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            harm_phase: 0,
            elapsed: MELODY_DECAY_SAMPLES,
            hz: 523,
            pan: StereoPan::clamped(142),
        }
    }

    fn strike(&mut self, hz: u16, pan: StereoPan) {
        self.hz = hz;
        self.elapsed = 0;
        self.phase = 0;
        self.harm_phase = 0;
        self.pan = pan;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= MELODY_DECAY_SAMPLES {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        self.harm_phase = self
            .harm_phase
            .wrapping_add(freq_to_inc(self.hz.saturating_mul(2)));

        let attack = (AUDIO_SAMPLE_RATE_HZ * 4) / 1_000;
        let env = if t < attack {
            (t * 256) / attack.max(1)
        } else {
            let rem = MELODY_DECAY_SAMPLES - t;
            let span = MELODY_DECAY_SAMPLES - attack;
            ((rem * rem) / span.max(1)) * 256 / span.max(1)
        };

        let fund = i32::from(WAVE_NYLON[(self.phase >> 27) as usize]);
        let harm = i32::from(WAVE_TRI[(self.harm_phase >> 27) as usize]) >> 2;
        let mono = ((fund + harm) * (env as i32) * 14) >> 8;
        self.pan.apply(mono)
    }
}

/// Warm round acoustic U-bass voice anchoring the tropical island groove.
#[derive(Clone, Copy, Debug)]
struct BassVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
}

impl BassVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            elapsed: BASS_DECAY_SAMPLES,
            hz: 131,
        }
    }

    fn pluck(&mut self, hz: u16) {
        self.hz = hz;
        self.elapsed = 0;
        self.phase = 0;
    }

    fn next_mono(&mut self) -> i32 {
        if self.elapsed >= BASS_DECAY_SAMPLES {
            return 0;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));

        let attack = (AUDIO_SAMPLE_RATE_HZ * 8) / 1_000;
        let env = if t < attack {
            (t * 256) / attack.max(1)
        } else {
            let rem = BASS_DECAY_SAMPLES - t;
            let span = BASS_DECAY_SAMPLES - attack;
            (rem * 256) / span.max(1)
        };

        let wave = i32::from(WAVE_NYLON[(self.phase >> 27) as usize]);
        (wave * (env as i32) * 16) >> 8
    }
}

/// Very gentle Pacific ocean surf bed (~7.5 s breathing wave cycle) underneath the ukulele.
#[derive(Clone, Copy, Debug)]
struct TropicalSurf {
    lfo_phase: u32,
    lp_l: i32,
    lp_r: i32,
}

impl TropicalSurf {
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
        self.lfo_phase = self.lfo_phase.wrapping_add(11_930);
        let lfo = i32::from(WAVE_TRI[(self.lfo_phase >> 27) as usize]);
        let gain = 72 + ((lfo * 40) >> 7);
        [
            ((self.lp_l >> 4) * gain) >> 8,
            ((self.lp_r >> 4) * gain) >> 8,
        ]
    }
}

/// One-shot ambient beach sound effect (seagull call, ocean wave swell, or tiki torch crackle).
#[derive(Clone, Copy, Debug)]
struct IslandFxVoice {
    kind: IslandFxKind,
    elapsed: u32,
    total: u32,
    phase: u32,
    lp: i32,
    pan: StereoPan,
}

impl IslandFxVoice {
    const fn start(kind: IslandFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            elapsed: 0,
            total: ISLAND_FX_SAMPLES,
            phase: 0,
            lp: 0,
            pan,
        }
    }

    fn is_active(&self) -> bool {
        self.elapsed < self.total
    }

    fn next_stereo(&mut self, noise: i32) -> [i32; 2] {
        if self.elapsed >= self.total {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        let rem = self.total - t;
        let env = if t < self.total / 4 {
            (t * 256) / (self.total / 4).max(1)
        } else {
            (rem * 256) / ((self.total * 3) / 4).max(1)
        };

        let mono = match self.kind {
            IslandFxKind::SeagullCall => {
                // Soft downward-gliding seagull whistle (~1250 Hz -> 880 Hz).
                let progress = (t * 370) / self.total.max(1);
                let hz = 1250u16.saturating_sub(progress as u16);
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                let w = i32::from(WAVE_NYLON[(self.phase >> 27) as usize]);
                (w * (env as i32) * 5) >> 8
            }
            IslandFxKind::OceanWaveSwell => {
                self.lp = (self.lp * 15 + noise) >> 4;
                ((self.lp >> 3) * (env as i32)) >> 8
            }
            IslandFxKind::TikiCrackle => {
                // Tiny warm wood/ember pops.
                let spark = if (t & 0x1FF) < 24 { noise >> 3 } else { 0 };
                (spark * (env as i32)) >> 9
            }
            IslandFxKind::DolphinSplash => {
                // Crisp initial water burst fading into a soft lagoon ripple.
                self.lp = (self.lp * 7 + noise) >> 3;
                let burst_env = if t < self.total / 3 {
                    ((self.total / 3 - t) * 256) / (self.total / 3).max(1)
                } else {
                    (rem * 96) / ((self.total * 2) / 3).max(1)
                };
                ((self.lp >> 3) * (burst_env as i32)) >> 8
            }
        };
        self.pan.apply(mono)
    }
}

/// Zero-heap, `#![no_std]` Hawaiian ukulele & tropical beach stereo synthesizer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UkuleleAudioSynth {
    song_idx: usize,
    bar_idx: usize,
    step_idx: usize,
    cycle_count: u8,
    sample_in_step: u32,
    strings: [UkuleleString; 4],
    melody: MelodyVoice,
    bass: BassVoice,
    surf: TropicalSurf,
    fx: Option<IslandFxVoice>,
    rng: Rng32,
}

impl UkuleleAudioSynth {
    /// Creates a ukulele synth starting on `initial_song % UKULELE_SONG_COUNT`.
    #[must_use]
    pub(crate) const fn with_song(initial_song: usize) -> Self {
        Self {
            song_idx: initial_song % UKULELE_SONG_COUNT,
            bar_idx: 0,
            step_idx: 0,
            cycle_count: 0,
            sample_in_step: STEP_SAMPLES,
            strings: [
                UkuleleString::silent(StereoPan::clamped(112)),
                UkuleleString::silent(StereoPan::clamped(122)),
                UkuleleString::silent(StereoPan::clamped(134)),
                UkuleleString::silent(StereoPan::clamped(144)),
            ],
            melody: MelodyVoice::silent(),
            bass: BassVoice::silent(),
            surf: TropicalSurf::new(),
            fx: None,
            rng: Rng32::new(0x00A1_0FA5 ^ ((initial_song as u32) * 0x45D9)),
        }
    }

    /// Currently playing Hawaiian island song index (`0..UKULELE_SONG_COUNT`).
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn song_index(&self) -> usize {
        self.song_idx
    }

    /// Triggers a subtle ambient beach sound effect (seagull, wave swell, or tiki crackle).
    pub(crate) fn trigger_island_fx(&mut self, kind: IslandFxKind, pan: StereoPan) {
        self.fx = Some(IslandFxVoice::start(kind, pan));
    }

    fn advance_step(&mut self) {
        let bar = ALOHA_OE_SECTIONS[self.song_idx][self.bar_idx];
        let chord = bar.chord;
        let strum = ISLAND_STRUM_PATTERN[self.step_idx];

        match strum {
            StrumKind::Down => {
                let vel = if self.step_idx == 0 { 15 } else { 12 };
                for (i, string) in self.strings.iter_mut().enumerate() {
                    string.pluck(chord.strings_hz[i], (i as u32) * STRUM_STAGGER_SAMPLES, vel);
                }
            }
            StrumKind::Up => {
                let vel = if self.step_idx == 5 { 11 } else { 9 };
                for (i, string) in self.strings.iter_mut().enumerate() {
                    let rev = (3 - i) as u32;
                    string.pluck(chord.strings_hz[i], rev * STRUM_STAGGER_SAMPLES, vel);
                }
            }
            StrumKind::Rest => {}
        }

        // Warm U-bass on beat 1 and gentle fifth pickup on step 4.
        if self.step_idx == 0 {
            self.bass.pluck(chord.bass_hz);
        } else if self.step_idx == 4 {
            self.bass.pluck(chord.bass_hz.saturating_mul(3) / 2);
        }

        // Singing fingerpicked "Aloha ʻOe" melody line.
        let melody_hz = bar.melody_hz[self.step_idx];
        if melody_hz > 0 {
            let pan = if (self.step_idx & 2) == 0 { 138 } else { 120 };
            self.melody.strike(melody_hz, StereoPan::clamped(pan));
        }

        self.step_idx = (self.step_idx + 1) % STEPS_PER_BAR;
        if self.step_idx == 0 {
            self.bar_idx = (self.bar_idx + 1) % BARS_PER_SONG;
            if self.bar_idx == 0 {
                self.cycle_count = self.cycle_count.saturating_add(1);
                if self.cycle_count >= CYCLES_PER_SONG {
                    self.cycle_count = 0;
                    self.song_idx = (self.song_idx + 1) % UKULELE_SONG_COUNT;
                }
            }
        }
    }
}

impl AudioSource for UkuleleAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            if self.sample_in_step >= STEP_SAMPLES {
                self.sample_in_step = 0;
                self.advance_step();
            }
            self.sample_in_step += 1;

            let mut left = 0i32;
            let mut right = 0i32;

            for string in &mut self.strings {
                let [sl, sr] = string.next_stereo();
                left += sl;
                right += sr;
            }

            let [ml, mr] = self.melody.next_stereo();
            left += ml;
            right += mr;

            let bass = self.bass.next_mono();
            left += bass;
            right += bass;

            let n_l = self.rng.next_noise_i32();
            let n_r = self.rng.next_noise_i32();
            let [surf_l, surf_r] = self.surf.next_stereo(n_l, n_r);
            left += surf_l;
            right += surf_r;

            if let Some(mut fx) = self.fx {
                let [fl, fr] = fx.next_stereo(n_l);
                left += fl;
                right += fr;
                self.fx = if fx.is_active() { Some(fx) } else { None };
            }

            frame[0] = left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            frame[1] = right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesizes_audible_stereo_ukulele_and_rotates_island_songs() {
        let mut synth = UkuleleAudioSynth::with_song(0);
        assert_eq!(synth.song_index(), 0);

        let mut buf = [[0i16; 2]; 512];
        let mut peak = 0u16;
        let mut stereo_diff = false;
        for _ in 0..16 {
            synth.mix_stereo_i16(&mut buf);
            for &[l, r] in &buf {
                peak = peak.max(l.unsigned_abs().max(r.unsigned_abs()));
                if l != r {
                    stereo_diff = true;
                }
            }
        }
        assert!(
            peak > 1_200,
            "ukulele strumming must be clearly audible (peak={peak})"
        );
        assert!(stereo_diff, "ukulele strings and surf must be stereo");

        // Advance through 2 full 8-bar cycles (128 steps) and verify rotation to song 1.
        for _ in 0..(BARS_PER_SONG * STEPS_PER_BAR * usize::from(CYCLES_PER_SONG) + 2) {
            synth.advance_step();
        }
        assert_eq!(synth.song_index(), 1);
    }
}
