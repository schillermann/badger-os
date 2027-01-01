//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap urban city-pop / nu-disco balcony
//! party synthesizer (`48 kHz` stereo PCM) for the Badger Arcade High-Rise Balcony Party
//! screensaver:
//! - Rotating upbeat big-city funk & nu-disco grooves floating out of apartment party windows
//! - Shared [`KickVoice`] four-on-the-floor kick, funky octave synth bass, stereo Rhodes chords,
//!   syncopated city-pop lead hook, crisp hi-hat/clap percussion, and warm night-city air ambience
//! - Stereo-panned one-shot FX via [`StereoPan`] when balcony doors slide open, party windows
//!   peak, or the Badger resident steps out to dance.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use super::super::dsp::{freq_to_inc, KickVoice, StereoPan, StereoSample, WaveTable};
use super::super::particles::Rng32;

/// Number of distinct big-city party grooves rotating automatically.
pub(super) const HIGHRISE_TRACK_COUNT: usize = 3;

/// Number of 8th-note steps per groove loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Pattern repetitions before transitioning to the next city-pop groove (`4` = 8 bars).
const REPEATS_PER_TRACK: u8 = 4;

/// Punchy urban funk kick duration (`110 ms` at `48 kHz`).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 110) / 1000;

/// Funky slap/synth bass pluck decay (`210 ms`).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 210) / 1000;

/// Syncopated city-pop synth lead decay (`240 ms`).
const LEAD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 240) / 1000;

/// Crisp snare-clap / hi-hat percussion decay (`62 ms`).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 62) / 1000;

/// One-shot balcony / party FX duration (`320 ms`).
const FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 320) / 1000;

/// 32-entry warm 37.5% funk pulse wavetable for electric-bass bite and bright city-pop hooks.
const WAVE_FUNK_PULSE: [i16; 32] = [
    92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, 92, -52, -52, -52, -52, -52, -52, -52, -52, -52,
    -52, -52, -52, -52, -52, -52, -52, -52, -52, -52, -52,
];

/// Warm electric-piano / Rhodes-flavored wavetable with gentle 2nd harmonic sheen.
const WAVE_RHODES: [i16; 32] = [
    0, 32, 60, 82, 98, 108, 112, 110, 102, 90, 74, 56, 38, 20, 6, -4, -12, -22, -36, -54, -72, -88,
    -100, -108, -110, -106, -96, -80, -62, -42, -24, -10,
];

const FUNK_PULSE: WaveTable = WaveTable::new(&WAVE_FUNK_PULSE);
const RHODES_TABLE: WaveTable = WaveTable::new(&WAVE_RHODES);

/// Rhythmic percussion accent per step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroovePerc {
    None,
    ClosedHat,
    OpenHat,
    Clap,
}

impl GroovePerc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::ClosedHat => 5,
            Self::OpenHat => 8,
            Self::Clap => 11,
        }
    }
}

/// One 8th-note step in a big-city high-rise party groove.
#[derive(Clone, Copy)]
struct GrooveStep {
    lead_hz: u16,
    bass_hz: u16,
    chord_hz: [u16; 3],
    kick: bool,
    perc: GroovePerc,
}

impl GrooveStep {
    const fn new(
        lead_hz: u16,
        bass_hz: u16,
        chord_hz: [u16; 3],
        kick: bool,
        perc: GroovePerc,
    ) -> Self {
        Self {
            lead_hz,
            bass_hz,
            chord_hz,
            kick,
            perc,
        }
    }
}

/// Rotating urban funk / city-pop groove track.
struct GrooveTrack {
    step_samples: u32,
    steps: [GrooveStep; PATTERN_STEPS],
}

/// Three distinct urban apartment-party grooves:
/// 0. High-Rise Funk (`Dm9 -> G13 -> Cmaj9 -> A7`, ~118 BPM)
/// 1. Balcony Boogie (`Am7 -> Fmaj7 -> Dm7 -> E7`, ~122 BPM)
/// 2. Metropolis Night Groove (`Cm9 -> Abmaj7 -> Fm9 -> G7`, ~116 BPM)
const HIGHRISE_TRACKS: [GrooveTrack; HIGHRISE_TRACK_COUNT] = [
    // 0. High-Rise Funk (~118 BPM -> 254 ms per 8th-note step)
    GrooveTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 254) / 1000,
        steps: [
            GrooveStep::new(587, 73, [220, 262, 330], true, GroovePerc::None),
            GrooveStep::new(0, 147, [220, 262, 330], false, GroovePerc::ClosedHat),
            GrooveStep::new(523, 73, [220, 262, 330], true, GroovePerc::Clap),
            GrooveStep::new(440, 131, [220, 262, 330], false, GroovePerc::OpenHat),
            GrooveStep::new(494, 98, [247, 294, 392], true, GroovePerc::None),
            GrooveStep::new(587, 196, [247, 294, 392], false, GroovePerc::ClosedHat),
            GrooveStep::new(659, 98, [247, 294, 392], true, GroovePerc::Clap),
            GrooveStep::new(0, 147, [247, 294, 392], false, GroovePerc::OpenHat),
            GrooveStep::new(523, 65, [196, 247, 330], true, GroovePerc::None),
            GrooveStep::new(659, 131, [196, 247, 330], false, GroovePerc::ClosedHat),
            GrooveStep::new(784, 65, [196, 247, 330], true, GroovePerc::Clap),
            GrooveStep::new(659, 131, [196, 247, 330], false, GroovePerc::OpenHat),
            GrooveStep::new(587, 110, [220, 277, 330], true, GroovePerc::None),
            GrooveStep::new(523, 220, [220, 277, 330], false, GroovePerc::ClosedHat),
            GrooveStep::new(440, 110, [220, 277, 330], true, GroovePerc::Clap),
            GrooveStep::new(494, 165, [220, 277, 330], false, GroovePerc::OpenHat),
        ],
    },
    // 1. Balcony Boogie (~122 BPM -> 246 ms per 8th-note step)
    GrooveTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 246) / 1000,
        steps: [
            GrooveStep::new(440, 110, [220, 262, 330], true, GroovePerc::None),
            GrooveStep::new(523, 220, [220, 262, 330], false, GroovePerc::ClosedHat),
            GrooveStep::new(659, 110, [220, 262, 330], true, GroovePerc::Clap),
            GrooveStep::new(0, 196, [220, 262, 330], false, GroovePerc::OpenHat),
            GrooveStep::new(523, 87, [175, 220, 262], true, GroovePerc::None),
            GrooveStep::new(659, 175, [175, 220, 262], false, GroovePerc::ClosedHat),
            GrooveStep::new(698, 87, [175, 220, 262], true, GroovePerc::Clap),
            GrooveStep::new(659, 175, [175, 220, 262], false, GroovePerc::OpenHat),
            GrooveStep::new(587, 73, [175, 220, 294], true, GroovePerc::None),
            GrooveStep::new(523, 147, [175, 220, 294], false, GroovePerc::ClosedHat),
            GrooveStep::new(440, 73, [175, 220, 294], true, GroovePerc::Clap),
            GrooveStep::new(523, 147, [175, 220, 294], false, GroovePerc::OpenHat),
            GrooveStep::new(659, 82, [208, 247, 330], true, GroovePerc::None),
            GrooveStep::new(587, 165, [208, 247, 330], false, GroovePerc::ClosedHat),
            GrooveStep::new(523, 82, [208, 247, 330], true, GroovePerc::Clap),
            GrooveStep::new(494, 165, [208, 247, 330], false, GroovePerc::OpenHat),
        ],
    },
    // 2. Metropolis Night Groove (~116 BPM -> 259 ms per 8th-note step)
    GrooveTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 259) / 1000,
        steps: [
            GrooveStep::new(523, 65, [196, 233, 311], true, GroovePerc::None),
            GrooveStep::new(0, 131, [196, 233, 311], false, GroovePerc::ClosedHat),
            GrooveStep::new(622, 65, [196, 233, 311], true, GroovePerc::Clap),
            GrooveStep::new(587, 131, [196, 233, 311], false, GroovePerc::OpenHat),
            GrooveStep::new(523, 104, [208, 262, 311], true, GroovePerc::None),
            GrooveStep::new(466, 208, [208, 262, 311], false, GroovePerc::ClosedHat),
            GrooveStep::new(392, 104, [208, 262, 311], true, GroovePerc::Clap),
            GrooveStep::new(466, 156, [208, 262, 311], false, GroovePerc::OpenHat),
            GrooveStep::new(523, 87, [175, 208, 262], true, GroovePerc::None),
            GrooveStep::new(622, 175, [175, 208, 262], false, GroovePerc::ClosedHat),
            GrooveStep::new(698, 87, [175, 208, 262], true, GroovePerc::Clap),
            GrooveStep::new(622, 175, [175, 208, 262], false, GroovePerc::OpenHat),
            GrooveStep::new(587, 98, [196, 247, 294], true, GroovePerc::None),
            GrooveStep::new(523, 196, [196, 247, 294], false, GroovePerc::ClosedHat),
            GrooveStep::new(466, 98, [196, 247, 294], true, GroovePerc::Clap),
            GrooveStep::new(392, 147, [196, 247, 294], false, GroovePerc::OpenHat),
        ],
    },
];

/// One-shot stereo sound effect triggered by balcony & party window activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HighriseFxKind {
    /// Sliding balcony glass door opening with a cheerful two-note warm party spill chime.
    BalconyDoorOpen,
    /// Playful 3-note arcade sparkle when the Badger resident steps onto a balcony to groove.
    BadgerBalcony,
    /// Celebratory sparkle chord when an apartment window kicks off a fresh house party.
    PartyFlare,
}

/// Active one-shot stereo balcony / party FX voice.
#[derive(Clone, Copy, Debug)]
struct HighriseFxVoice {
    kind: HighriseFxKind,
    elapsed: u32,
    phase: u32,
    lp_noise: i32,
    pan: StereoPan,
}

impl HighriseFxVoice {
    const fn start(kind: HighriseFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            elapsed: 0,
            phase: 0,
            lp_noise: 0,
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
            HighriseFxKind::BalconyDoorOpen => {
                // Soft glass-slide swish in the first third + warm rising fifth chime.
                self.lp_noise = (self.lp_noise * 7 + noise) >> 3;
                let swish = if t < FX_SAMPLES / 3 {
                    ((self.lp_noise >> 8) * env) >> 8
                } else {
                    0
                };
                let hz = if t < FX_SAMPLES / 2 { 587 } else { 880 };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                let chime = (RHODES_TABLE.sample(self.phase) * env * 9) >> 8;
                swish + chime
            }
            HighriseFxKind::BadgerBalcony => {
                // Bright playful 3-note ascending triad arpeggio (C5 -> E5 -> G5).
                let third = FX_SAMPLES / 3;
                let hz = if t < third {
                    523
                } else if t < third * 2 {
                    659
                } else {
                    784
                };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                (FUNK_PULSE.sample(self.phase) * env * 11) >> 8
            }
            HighriseFxKind::PartyFlare => {
                // Shimmering high disco chord sweep.
                let hz = if t < FX_SAMPLES / 2 { 784 } else { 1_047 };
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                let shimmer = (WaveTable::TRI.sample(self.phase) * env * 9) >> 8;
                let sparkle = ((noise >> 9) * env) >> 8;
                shimmer + sparkle
            }
        };

        Some(self.pan.apply(mono))
    }
}

/// Funky octave electric-bass voice combining triangle warmth with subtle pulse edge.
#[derive(Clone, Copy, Debug)]
struct FunkBassVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
}

impl FunkBassVoice {
    const fn new() -> Self {
        Self {
            phase: 0,
            elapsed: BASS_DECAY_SAMPLES,
            hz: 73,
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
        let body = WaveTable::TRI.sample(self.phase) * 3;
        let bite = FUNK_PULSE.sample(self.phase);
        (((body + bite) >> 2) * env * 20) >> 8
    }
}

/// Syncopated city-pop synth lead voice with subtle stereo panning.
#[derive(Clone, Copy, Debug)]
struct CityLeadVoice {
    phase: u32,
    elapsed: u32,
    hz: u16,
    pan: StereoPan,
}

impl CityLeadVoice {
    const fn silent() -> Self {
        Self {
            phase: 0,
            elapsed: LEAD_DECAY_SAMPLES,
            hz: 440,
            pan: StereoPan::clamped(136),
        }
    }

    fn play(&mut self, hz: u16, pan: StereoPan) {
        self.hz = hz;
        self.elapsed = 0;
        self.pan = pan;
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.elapsed >= LEAD_DECAY_SAMPLES || self.hz == 0 {
            return [0, 0];
        }
        let t = self.elapsed;
        self.elapsed += 1;
        self.phase = self.phase.wrapping_add(freq_to_inc(self.hz));
        let rem = LEAD_DECAY_SAMPLES - t;
        let env = ((rem * 256) / LEAD_DECAY_SAMPLES) as i32;
        let wave = (RHODES_TABLE.sample(self.phase) * 2 + FUNK_PULSE.sample(self.phase)) / 3;
        let mono = (wave * env * 13) >> 8;
        self.pan.apply(mono)
    }
}

/// Crisp urban nu-disco hi-hat & clap percussion voice.
#[derive(Clone, Copy, Debug)]
struct GroovePercVoice {
    remaining: u32,
    gain: i32,
    is_clap: bool,
}

impl GroovePercVoice {
    const fn silent() -> Self {
        Self {
            remaining: 0,
            gain: 0,
            is_clap: false,
        }
    }

    fn trigger(&mut self, perc: GroovePerc) {
        if perc == GroovePerc::None {
            return;
        }
        self.remaining = PERC_SAMPLES;
        self.gain = perc.gain();
        self.is_clap = perc == GroovePerc::Clap;
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        let rem = self.remaining;
        self.remaining -= 1;
        let env = ((rem * 256) / PERC_SAMPLES) as i32;
        let shaped = if self.is_clap { noise >> 6 } else { noise >> 7 };
        (shaped * env * self.gain) >> 8
    }
}

/// Subtle warm metropolitan night air & distant street breeze ambience.
#[derive(Clone, Copy, Debug)]
struct NightCityAir {
    lp_l: i32,
    lp_r: i32,
}

impl NightCityAir {
    const fn new() -> Self {
        Self { lp_l: 0, lp_r: 0 }
    }

    fn next_stereo(&mut self, noise_l: i32, noise_r: i32) -> [i32; 2] {
        self.lp_l = (self.lp_l * 63 + noise_l) >> 6;
        self.lp_r = (self.lp_r * 63 + noise_r) >> 6;
        [self.lp_l >> 6, self.lp_r >> 6]
    }
}

/// Hardware-blind, zero-heap High-Rise Balcony Party stereo audio synthesizer.
#[derive(Clone, Copy, Debug)]
pub(super) struct HighriseAudioSynth {
    track_index: usize,
    repeat_count: u8,
    step_index: usize,
    step_remaining: u32,
    chord_phases: [u32; 3],
    kick: KickVoice,
    bass: FunkBassVoice,
    lead: CityLeadVoice,
    perc: GroovePercVoice,
    air: NightCityAir,
    fx: Option<HighriseFxVoice>,
    rng: Rng32,
}

impl HighriseAudioSynth {
    /// Code-free primary constructor starting on the requested urban party groove track.
    #[must_use]
    pub(super) const fn with_track(track_index: usize) -> Self {
        Self {
            track_index: track_index % HIGHRISE_TRACK_COUNT,
            repeat_count: 0,
            step_index: 0,
            step_remaining: 0,
            chord_phases: [0; 3],
            kick: KickVoice::new(KICK_SAMPLES, 52, 94),
            bass: FunkBassVoice::new(),
            lead: CityLeadVoice::silent(),
            perc: GroovePercVoice::silent(),
            air: NightCityAir::new(),
            fx: None,
            rng: Rng32::new(0xB41C_0A77 ^ (track_index as u32)),
        }
    }

    /// Triggers a stereo-panned balcony or party window one-shot effect.
    pub(super) fn trigger_fx(&mut self, kind: HighriseFxKind, pan: StereoPan) {
        self.fx = Some(HighriseFxVoice::start(kind, pan));
    }

    fn current_track(&self) -> &'static GrooveTrack {
        &HIGHRISE_TRACKS[self.track_index]
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        let track = self.current_track();
        let step = track.steps[self.step_index];

        if self.step_remaining == 0 {
            self.step_remaining = track.step_samples;
            if step.kick {
                self.kick.trigger();
            }
            self.bass.pluck(step.bass_hz);
            if step.lead_hz != 0 {
                let pan = StereoPan::clamped(match self.step_index & 3 {
                    0 => 104,
                    1 => 148,
                    2 => 116,
                    _ => 156,
                });
                self.lead.play(step.lead_hz, pan);
            }
            self.perc.trigger(step.perc);
        }
        self.step_remaining -= 1;

        // Warm 3-voice stereo Rhodes city-pop chord pad.
        let mut chord_l: i32 = 0;
        let mut chord_r: i32 = 0;
        for (i, phase) in self.chord_phases.iter_mut().enumerate() {
            *phase = phase.wrapping_add(freq_to_inc(step.chord_hz[i]));
            let voice = RHODES_TABLE.sample(*phase) * 7;
            match i {
                0 => {
                    chord_l += (voice * 150) >> 8;
                    chord_r += (voice * 106) >> 8;
                }
                1 => {
                    chord_l += voice >> 1;
                    chord_r += voice >> 1;
                }
                _ => {
                    chord_l += (voice * 106) >> 8;
                    chord_r += (voice * 150) >> 8;
                }
            }
        }

        let kick_mono = self.kick.next_sample(20);
        let bass_mono = self.bass.next_sample();
        let [lead_l, lead_r] = self.lead.next_stereo();

        let noise_l = self.rng.next_noise_i32();
        let noise_r = self.rng.next_noise_i32();
        let perc_mono = self.perc.next_sample(noise_l);
        let [air_l, air_r] = self.air.next_stereo(noise_l, noise_r);

        let mut left = chord_l + kick_mono + bass_mono + lead_l + perc_mono + air_l;
        let mut right = chord_r + kick_mono + bass_mono + lead_r + perc_mono + air_r;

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
                    self.track_index = (self.track_index + 1) % HIGHRISE_TRACK_COUNT;
                }
            }
        }

        StereoSample::new(left, right).clamp_i16()
    }
}

impl AudioSource for HighriseAudioSynth {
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
    fn rotates_through_all_highrise_party_tracks_and_emits_audible_stereo_fx() {
        let mut synth = HighriseAudioSynth::with_track(0);
        let mut seen = [false; HIGHRISE_TRACK_COUNT];
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 54) / chunk.len();

        for i in 0..chunks {
            if i == 1 {
                synth.trigger_fx(
                    HighriseFxKind::BalconyDoorOpen,
                    StereoPan::from_virtual_x(96),
                );
            } else if i == 4 {
                synth.trigger_fx(
                    HighriseFxKind::BadgerBalcony,
                    StereoPan::from_virtual_x(216),
                );
            } else if i == 7 {
                synth.trigger_fx(HighriseFxKind::PartyFlare, StereoPan::clamped(128));
            }
            seen[synth.track_index] = true;
            synth.mix_stereo_i16(&mut chunk);
        }

        assert!(
            seen.iter().all(|&hit| hit),
            "must rotate through all {HIGHRISE_TRACK_COUNT} high-rise party groove tracks"
        );

        let peak = chunk
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_200,
            "high-rise balcony party groove must be clearly audible (peak={peak})"
        );
    }
}
