//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Bollywood palace dance stereo
//! synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Bollywood Dance screensaver:
//! - Three rotating festive Bollywood & Bhangra dance grooves in Indian-inspired melodic scales
//! - Shared [`KickVoice`] for the punchy Dhol / Dholak bass drum, resonant Tanpura drone & lush
//!   filmi string chords, plucked Sitar/Shenai lead via [`WaveTable`], and crisp Tabla + Ghungroo
//!   (ankle bells) percussion
//! - Stereo-panned one-shot FX via [`StereoPan`] for choreography flourishes, marigold petal
//!   showers, and Badger mascot dance cameos.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use super::super::dsp::{freq_to_inc, KickVoice, StereoPan, StereoSample, WaveTable};
use super::super::particles::Rng32;

/// Number of distinct Bollywood & Bhangra dance tracks rotating automatically.
pub(super) const BOLLYWOOD_TRACK_COUNT: usize = 3;

/// Number of 8th-note steps per groove loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Pattern repetitions before transitioning to the next Bollywood track (`4` = 8 bars).
const REPEATS_PER_TRACK: u8 = 4;

/// Punchy Dhol / Dholak bass head duration (`115 ms` at `48 kHz`).
const DHOL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 115) / 1000;

/// Plucked Sitar / Shenai lead decay (`230 ms`).
const SITAR_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 230) / 1000;

/// Warm bass / tanpura pluck decay (`200 ms`).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 200) / 1000;

/// Tabla & Ghungroo ankle-bell percussion decay (`72 ms`).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 72) / 1000;

/// One-shot Bollywood festival FX duration (`340 ms`).
const FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 340) / 1000;

/// 32-entry bright harmonic wavetable evoking a plucked Sitar / festive Shenai lead.
const WAVE_SITAR: [i16; 32] = [
    0, 56, 98, 118, 92, 48, 72, 112, 122, 84, 34, 10, -28, -68, -96, -74, -36, -64, -108, -124,
    -96, -48, -18, 14, 46, 78, 52, 12, -32, -70, -54, -22,
];

/// 32-entry lush bowed filmi string & tanpura pad wavetable.
const WAVE_FILMI_STRING: [i16; 32] = [
    0, 28, 54, 78, 96, 108, 114, 112, 104, 92, 76, 58, 38, 18, 2, -12, -26, -42, -60, -78, -94,
    -106, -112, -110, -102, -88, -72, -54, -38, -24, -14, -6,
];

const SITAR_TABLE: WaveTable = WaveTable::new(&WAVE_SITAR);
const FILMI_STRING_TABLE: WaveTable = WaveTable::new(&WAVE_FILMI_STRING);

/// Rhythmic Indian percussion accent per step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BollywoodPerc {
    None,
    /// Resonant high tabla *tin/na* stroke.
    TablaTin,
    /// Sparkling brass ghungroo ankle-bell shimmer.
    Ghungroo,
    /// Energetic dhol wooden rim strike / handclap.
    DholRim,
}

impl BollywoodPerc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::TablaTin => 10,
            Self::Ghungroo => 8,
            Self::DholRim => 12,
        }
    }
}

/// One 8th-note step in a Bollywood dance groove.
#[derive(Clone, Copy)]
struct DanceStep {
    lead_hz: u16,
    bass_hz: u16,
    chord_hz: [u16; 3],
    dhol: bool,
    perc: BollywoodPerc,
}

impl DanceStep {
    const fn new(
        lead_hz: u16,
        bass_hz: u16,
        chord_hz: [u16; 3],
        dhol: bool,
        perc: BollywoodPerc,
    ) -> Self {
        Self {
            lead_hz,
            bass_hz,
            chord_hz,
            dhol,
            perc,
        }
    }
}

/// Rotating Bollywood / Bhangra dance track.
struct DanceTrack {
    step_samples: u32,
    drone_hz: u16,
    steps: [DanceStep; PATTERN_STEPS],
}

/// Three distinct festive Bollywood & Bhangra dance grooves:
/// 0. Palace Celebration (Bhairav / Hijaz raga hook in C, ~128 BPM)
/// 1. Royal Bhangra (Khamaj / Mixolydian festival bounce in D, ~132 BPM)
/// 2. Moonlight Taj (Joyful Bilawal filmi dance groove in A, ~122 BPM)
const BOLLYWOOD_TRACKS: [DanceTrack; BOLLYWOOD_TRACK_COUNT] = [
    // 0. Palace Celebration (~128 BPM -> 234 ms per 8th-note step, C Bhairav/Hijaz: C Db E F G Ab B C)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 234) / 1000,
        drone_hz: 131, // C3 Tanpura Sa drone
        steps: [
            DanceStep::new(523, 65, [262, 330, 392], true, BollywoodPerc::Ghungroo),
            DanceStep::new(554, 131, [262, 330, 392], false, BollywoodPerc::TablaTin),
            DanceStep::new(659, 65, [262, 330, 392], true, BollywoodPerc::DholRim),
            DanceStep::new(698, 131, [262, 330, 392], false, BollywoodPerc::Ghungroo),
            DanceStep::new(784, 98, [262, 330, 392], true, BollywoodPerc::TablaTin),
            DanceStep::new(698, 196, [262, 330, 392], false, BollywoodPerc::Ghungroo),
            DanceStep::new(659, 98, [262, 330, 392], true, BollywoodPerc::DholRim),
            DanceStep::new(554, 131, [262, 330, 392], false, BollywoodPerc::TablaTin),
            DanceStep::new(659, 87, [277, 349, 415], true, BollywoodPerc::Ghungroo),
            DanceStep::new(698, 175, [277, 349, 415], false, BollywoodPerc::TablaTin),
            DanceStep::new(831, 87, [277, 349, 415], true, BollywoodPerc::DholRim),
            DanceStep::new(784, 175, [277, 349, 415], false, BollywoodPerc::Ghungroo),
            DanceStep::new(698, 98, [247, 330, 392], true, BollywoodPerc::TablaTin),
            DanceStep::new(659, 196, [247, 330, 392], false, BollywoodPerc::Ghungroo),
            DanceStep::new(554, 65, [262, 330, 392], true, BollywoodPerc::DholRim),
            DanceStep::new(523, 131, [262, 330, 392], false, BollywoodPerc::Ghungroo),
        ],
    },
    // 1. Royal Bhangra (~132 BPM -> 227 ms per 8th-note step, D Khamaj: D E F# G A B C D)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 227) / 1000,
        drone_hz: 147, // D3 Tanpura Sa drone
        steps: [
            DanceStep::new(587, 73, [294, 370, 440], true, BollywoodPerc::DholRim),
            DanceStep::new(659, 147, [294, 370, 440], false, BollywoodPerc::Ghungroo),
            DanceStep::new(740, 73, [294, 370, 440], true, BollywoodPerc::TablaTin),
            DanceStep::new(880, 147, [294, 370, 440], true, BollywoodPerc::Ghungroo),
            DanceStep::new(784, 98, [262, 330, 392], false, BollywoodPerc::DholRim),
            DanceStep::new(740, 196, [262, 330, 392], true, BollywoodPerc::TablaTin),
            DanceStep::new(659, 98, [262, 330, 392], false, BollywoodPerc::Ghungroo),
            DanceStep::new(587, 147, [294, 370, 440], true, BollywoodPerc::DholRim),
            DanceStep::new(740, 73, [294, 370, 440], true, BollywoodPerc::Ghungroo),
            DanceStep::new(880, 147, [294, 370, 440], false, BollywoodPerc::TablaTin),
            DanceStep::new(988, 73, [294, 370, 440], true, BollywoodPerc::DholRim),
            DanceStep::new(880, 147, [294, 370, 440], false, BollywoodPerc::Ghungroo),
            DanceStep::new(784, 110, [262, 330, 440], true, BollywoodPerc::TablaTin),
            DanceStep::new(740, 220, [262, 330, 440], false, BollywoodPerc::Ghungroo),
            DanceStep::new(659, 73, [294, 370, 440], true, BollywoodPerc::DholRim),
            DanceStep::new(587, 147, [294, 370, 440], false, BollywoodPerc::TablaTin),
        ],
    },
    // 2. Moonlight Taj (~122 BPM -> 246 ms per 8th-note step, A Bilawal/Major filmi groove)
    DanceTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 246) / 1000,
        drone_hz: 110, // A2 Tanpura Sa drone
        steps: [
            DanceStep::new(440, 110, [220, 277, 330], true, BollywoodPerc::Ghungroo),
            DanceStep::new(554, 220, [220, 277, 330], false, BollywoodPerc::TablaTin),
            DanceStep::new(659, 110, [220, 277, 330], true, BollywoodPerc::DholRim),
            DanceStep::new(740, 165, [220, 277, 330], false, BollywoodPerc::Ghungroo),
            DanceStep::new(659, 73, [220, 294, 370], true, BollywoodPerc::TablaTin),
            DanceStep::new(587, 147, [220, 294, 370], false, BollywoodPerc::Ghungroo),
            DanceStep::new(554, 73, [220, 294, 370], true, BollywoodPerc::DholRim),
            DanceStep::new(494, 147, [220, 294, 370], false, BollywoodPerc::TablaTin),
            DanceStep::new(554, 82, [247, 330, 415], true, BollywoodPerc::Ghungroo),
            DanceStep::new(659, 165, [247, 330, 415], false, BollywoodPerc::TablaTin),
            DanceStep::new(831, 82, [247, 330, 415], true, BollywoodPerc::DholRim),
            DanceStep::new(880, 165, [247, 330, 415], false, BollywoodPerc::Ghungroo),
            DanceStep::new(740, 110, [220, 277, 330], true, BollywoodPerc::TablaTin),
            DanceStep::new(659, 220, [220, 277, 330], false, BollywoodPerc::Ghungroo),
            DanceStep::new(554, 110, [220, 277, 330], true, BollywoodPerc::DholRim),
            DanceStep::new(440, 165, [220, 277, 330], false, BollywoodPerc::Ghungroo),
        ],
    },
];

/// One-shot stereo sound effect triggered by Bollywood choreography & festival events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BollywoodFxKind {
    /// Sparkling ghungroo ankle-bell cascade & sitar run on choreography transitions.
    GhungrooFlourish,
    /// Cheerful ascending Indian-scale chime when the festive Badger mascot joins the dance.
    BadgerCameo,
    /// Warm shimmering breeze & chime when marigold petals shower over the courtyard.
    PetalShower,
}

/// Active one-shot stereo Bollywood festival FX voice.
#[derive(Clone, Copy, Debug)]
struct BollywoodFxVoice {
    kind: BollywoodFxKind,
    elapsed: u32,
    phase: u32,
    bell_phase: u32,
    pan: StereoPan,
}

impl BollywoodFxVoice {
    const fn start(kind: BollywoodFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            elapsed: 0,
            phase: 0,
            bell_phase: 0,
            pan,
        }
    }

    fn next_stereo(&mut self, noise: i32) -> Option<[i32; 2]> {
        if self.elapsed >= FX_SAMPLES {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        let rem = FX_SAMPLES - t;
        let env = ((rem * 256) / FX_SAMPLES) as i32;

        let mono = match self.kind {
            BollywoodFxKind::GhungrooFlourish => {
                // Fast ascending Bhairav sitar ornament + shimmering brass ankle bells.
                let quarter = FX_SAMPLES / 4;
                let hz = if t < quarter {
                    523
                } else if t < quarter * 2 {
                    659
                } else if t < quarter * 3 {
                    784
                } else {
                    1_047
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                self.bell_phase = self.bell_phase.wrapping_add(freq_to_inc(3_120));
                let sitar = (SITAR_TABLE.sample(self.phase) * env * 9) >> 8;
                let bells =
                    ((WaveTable::TRI.sample(self.bell_phase) * 4 + (noise >> 8)) * env) >> 8;
                sitar + bells
            }
            BollywoodFxKind::BadgerCameo => {
                // Playful 3-note royal sitar fanfare (D5 -> F#5 -> A5).
                let third = FX_SAMPLES / 3;
                let hz = if t < third {
                    587
                } else if t < third * 2 {
                    740
                } else {
                    880
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                (SITAR_TABLE.sample(self.phase) * env * 11) >> 8
            }
            BollywoodFxKind::PetalShower => {
                // Gentle shimmering high-register chime sparkle.
                let hz = if t < FX_SAMPLES / 2 { 880 } else { 1_175 };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                let chime = (WaveTable::TRI.sample(self.phase) * env * 8) >> 8;
                let breeze = ((noise >> 9) * env) >> 8;
                chime + breeze
            }
        };

        Some(self.pan.apply(mono))
    }
}

/// Plucked Sitar / Shenai lead voice with subtle stereo panning.
#[derive(Clone, Copy, Debug)]
struct SitarLeadVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
    pan: StereoPan,
}

impl SitarLeadVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            elapsed: SITAR_DECAY_SAMPLES,
            hz: 523,
            pan: StereoPan::clamped(128),
        }
    }

    fn pluck(&mut self, hz: u16, pan: StereoPan) {
        self.hz = hz;
        self.elapsed = 0;
        self.pan = pan;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= SITAR_DECAY_SAMPLES || self.hz == 0 {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        // Subtle Indian meend/vibrato shimmer after the initial pluck attack.
        let vib = if t > 1_200 && ((t >> 9) & 1) == 0 {
            2
        } else {
            0
        };
        self.phase = self
            .phase
            .wrapping_add(freq_to_inc(self.hz.saturating_add(vib)));
        let rem = SITAR_DECAY_SAMPLES - t;
        let env = ((rem * 256) / SITAR_DECAY_SAMPLES) as i32;
        let wave = (SITAR_TABLE.sample(self.phase) * 2 + WaveTable::TRI.sample(self.phase)) / 3;
        let mono = (wave * env * 13) >> 8;
        self.pan.apply(mono)
    }
}

/// Warm Bollywood bass / lower-register rhythmic pulse voice.
#[derive(Clone, Copy, Debug)]
struct FilmiBassVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
}

impl FilmiBassVoice {
    const fn new() -> Self {
        Self {
            phase: 0,
            elapsed: BASS_DECAY_SAMPLES,
            hz: 65,
        }
    }

    fn pluck(&mut self, hz: u16) {
        self.hz = hz;
        self.elapsed = 0;
    }

    fn next_sample(&mut self) -> i32 {
        if self.elapsed >= BASS_DECAY_SAMPLES || self.hz == 0 {
            return 0;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        let rem = BASS_DECAY_SAMPLES - t;
        let env = ((rem * 256) / BASS_DECAY_SAMPLES) as i32;
        let body = WaveTable::TRI.sample(self.phase) * 3 + FILMI_STRING_TABLE.sample(self.phase);
        (((body >> 2) * env) * 18) >> 8
    }
}

/// Tabla *tin*, brass ghungroo ankle-bell shimmer, and dhol wooden rim percussion voice.
#[derive(Clone, Copy, Debug)]
struct BollywoodPercVoice {
    remaining: u32,
    kind: BollywoodPerc,
    ring_phase: u32,
}

impl BollywoodPercVoice {
    const fn silent() -> Self {
        Self {
            remaining: 0,
            kind: BollywoodPerc::None,
            ring_phase: 0,
        }
    }

    fn trigger(&mut self, kind: BollywoodPerc) {
        if kind == BollywoodPerc::None {
            return;
        }
        self.remaining = PERC_SAMPLES;
        self.kind = kind;
        self.ring_phase = 0;
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        let rem = self.remaining;
        self.remaining -= 1;
        let env = ((rem * 256) / PERC_SAMPLES) as i32;
        let gain = self.kind.gain();

        let raw = match self.kind {
            BollywoodPerc::None => 0,
            BollywoodPerc::TablaTin => {
                // Resonant pitched tabla harmonic ring (~390 Hz) + crisp slap transient.
                self.ring_phase = self.ring_phase.wrapping_add(freq_to_inc(392));
                WaveTable::TRI.sample(self.ring_phase) + (noise >> 8)
            }
            BollywoodPerc::Ghungroo => {
                // Shimmering high brass ankle-bell jingle.
                self.ring_phase = self.ring_phase.wrapping_add(freq_to_inc(2_840));
                (WaveTable::TRI.sample(self.ring_phase) >> 1) + (noise >> 7)
            }
            BollywoodPerc::DholRim => {
                // Crisp wooden rim / rhythmic clap.
                noise >> 6
            }
        };

        (raw * env * gain) >> 8
    }
}

/// Hardware-blind, zero-heap Bollywood Palace Dance stereo audio synthesizer.
#[derive(Clone, Copy, Debug)]
pub(super) struct BollywoodAudioSynth {
    track_index: usize,
    repeat_count: u8,
    step_index: usize,
    step_remaining: u32,
    drone_phase: u32,
    chord_phases: [u32; 3],
    dhol: KickVoice,
    bass: FilmiBassVoice,
    sitar: SitarLeadVoice,
    perc: BollywoodPercVoice,
    fx: Option<BollywoodFxVoice>,
    rng: Rng32,
}

impl BollywoodAudioSynth {
    /// Code-free primary constructor starting on the requested Bollywood dance track.
    #[must_use]
    pub(super) const fn with_track(track_index: usize) -> Self {
        Self {
            track_index: track_index % BOLLYWOOD_TRACK_COUNT,
            repeat_count: 0,
            step_index: 0,
            step_remaining: 0,
            drone_phase: 0,
            chord_phases: [0; 3],
            dhol: KickVoice::new(DHOL_SAMPLES, 58, 108),
            bass: FilmiBassVoice::new(),
            sitar: SitarLeadVoice::silent(),
            perc: BollywoodPercVoice::silent(),
            fx: None,
            rng: Rng32::new(0xB011_900D ^ (track_index as u32)),
        }
    }

    /// Triggers a stereo-panned Bollywood choreography or festival one-shot effect.
    pub(super) fn trigger_fx(&mut self, kind: BollywoodFxKind, pan: StereoPan) {
        self.fx = Some(BollywoodFxVoice::start(kind, pan));
    }

    fn current_track(&self) -> &'static DanceTrack {
        &BOLLYWOOD_TRACKS[self.track_index]
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        let track = self.current_track();
        let step = track.steps[self.step_index];

        if self.step_remaining == 0 {
            self.step_remaining = track.step_samples;
            if step.dhol {
                self.dhol.trigger();
            }
            self.bass.pluck(step.bass_hz);
            if step.lead_hz != 0 {
                let pan = StereoPan::clamped(match self.step_index & 3 {
                    0 => 102,
                    1 => 152,
                    2 => 116,
                    _ => 144,
                });
                self.sitar.pluck(step.lead_hz, pan);
            }
            self.perc.trigger(step.perc);
        }
        self.step_remaining -= 1;

        // Warm continuous Tanpura Sa drone grounding the raga harmony.
        self.drone_phase = self.drone_phase.wrapping_add(freq_to_inc(track.drone_hz));
        let drone = (FILMI_STRING_TABLE.sample(self.drone_phase) * 5) >> 1;

        // Lush 3-voice stereo Bollywood filmi string pad.
        let mut chord_l: i32 = drone;
        let mut chord_r: i32 = drone;
        for (i, phase) in self.chord_phases.iter_mut().enumerate() {
            *phase = phase.wrapping_add(freq_to_inc(step.chord_hz[i]));
            let voice = FILMI_STRING_TABLE.sample(*phase) * 6;
            match i {
                0 => {
                    chord_l += (voice * 156) >> 8;
                    chord_r += (voice * 100) >> 8;
                }
                1 => {
                    chord_l += voice >> 1;
                    chord_r += voice >> 1;
                }
                _ => {
                    chord_l += (voice * 100) >> 8;
                    chord_r += (voice * 156) >> 8;
                }
            }
        }

        let dhol_mono = self.dhol.next_sample(21);
        let bass_mono = self.bass.next_sample();
        let [sitar_l, sitar_r] = self.sitar.next_stereo();

        let noise_l = self.rng.next_noise_i32();
        let noise_r = self.rng.next_noise_i32();
        let perc_mono = self.perc.next_sample(noise_l);

        let mut left = chord_l + dhol_mono + bass_mono + sitar_l + perc_mono;
        let mut right = chord_r + dhol_mono + bass_mono + sitar_r + perc_mono;

        if let Some(mut fx) = self.fx {
            if let Some([fl, fr]) = fx.next_stereo(noise_r) {
                left += fl;
                right += fr;
                self.fx = Some(fx);
            } else {
                self.fx = None;
            }
        }

        if self.step_remaining == 0 {
            self.step_index += 1;
            if self.step_index >= PATTERN_STEPS {
                self.step_index = 0;
                self.repeat_count += 1;
                if self.repeat_count >= REPEATS_PER_TRACK {
                    self.repeat_count = 0;
                    self.track_index = (self.track_index + 1) % BOLLYWOOD_TRACK_COUNT;
                }
            }
        }

        StereoSample::new(left, right).clamp_i16()
    }
}

impl AudioSource for BollywoodAudioSynth {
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
    fn rotates_through_all_bollywood_tracks_and_emits_audible_stereo_fx() {
        let mut synth = BollywoodAudioSynth::with_track(0);
        let mut seen = [false; BOLLYWOOD_TRACK_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 52) / chunk.len();

        for i in 0..chunks {
            if i == 1 {
                synth.trigger_fx(
                    BollywoodFxKind::GhungrooFlourish,
                    StereoPan::from_virtual_x(160),
                );
            } else if i == 4 {
                synth.trigger_fx(BollywoodFxKind::BadgerCameo, StereoPan::from_virtual_x(272));
            } else if i == 7 {
                synth.trigger_fx(BollywoodFxKind::PetalShower, StereoPan::clamped(128));
            }
            seen[synth.track_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }

        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {BOLLYWOOD_TRACK_COUNT} Bollywood dance tracks"
        );

        let peak = chunk
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_200,
            "Bollywood palace dance synth must be clearly audible (peak={peak})"
        );
    }
}
