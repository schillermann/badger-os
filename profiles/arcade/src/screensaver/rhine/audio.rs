//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap Rhine party-boat stereo synthesizer
//! (`48 kHz` stereo PCM) for the Badger Arcade Rhine Party Pier screensaver:
//! - Two rotating upbeat Rhineland summer-party & sunset-cruise dance grooves whose volume swells
//!   as the party boat docks at the pier and softens into gentle Rhine river ambience when away
//! - Soft continuous stereo Rhine river water lapping & breeze bed
//! - Authentic stereo nautical FX: deep dual-tone riverboat arrival horn, brass docking bell
//!   chime when the gangway lowers, and farewell departure horn blast.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use super::super::dsp::{freq_to_inc, KickVoice, StereoPan, StereoSample, WaveTable};
use super::super::particles::Rng32;

/// Number of rotating Rhine party-boat dance tracks.
pub(super) const RHINE_TRACK_COUNT: usize = 2;

/// Number of 8th-note steps per groove loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Pattern repetitions before rotating to the next party-boat track.
const REPEATS_PER_TRACK: u8 = 4;

/// Step duration (`240 ms` -> 125 BPM sunny European party-boat tempo).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 240) / 1_000;

/// Kick drum duration (`115 ms`).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 115) / 1_000;

/// Hi-hat / clap percussion duration (`55 ms`).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 55) / 1_000;

/// Party synth lead decay (`200 ms`).
const LEAD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 200) / 1_000;

/// Bouncy bass decay (`210 ms`).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 210) / 1_000;

/// 32-entry bright brassy euro-party synth wavetable (`-96..=96`).
const WAVE_PARTY_LEAD: [i16; 32] = [
    0, 38, 72, 92, 96, 86, 68, 52, 46, 56, 72, 82, 74, 52, 24, 4, 0, -38, -72, -92, -96, -86, -68,
    -52, -46, -56, -72, -82, -74, -52, -24, -4,
];

/// 32-entry warm riverboat saw-bass wavetable (`-92..=92`).
const WAVE_PARTY_BASS: [i16; 32] = [
    -92, -86, -80, -74, -68, -62, -56, -50, -44, -38, -32, -26, -20, -14, -8, -2, 4, 10, 16, 22,
    28, 34, 40, 46, 52, 58, 64, 70, 76, 82, 88, 92,
];

const TABLE_LEAD: WaveTable = WaveTable::new(&WAVE_PARTY_LEAD);
const TABLE_BASS: WaveTable = WaveTable::new(&WAVE_PARTY_BASS);

/// One-shot stereo nautical sound effect triggered by [`super::RhineScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RhineFxKind {
    /// Deep, warm dual-tone Rhine riverboat horn as the party ship glides toward the pier.
    ShipHornArrive,
    /// Bright brass ship's bell double-chime when the boat moors and lowers the gangway.
    DockBell,
    /// Cheerful double-blast farewell riverboat horn as the party ship casts off.
    ShipHornDepart,
}

impl RhineFxKind {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::ShipHornArrive => (AUDIO_SAMPLE_RATE_HZ * 13) / 10,
            Self::DockBell => (AUDIO_SAMPLE_RATE_HZ * 75) / 100,
            Self::ShipHornDepart => (AUDIO_SAMPLE_RATE_HZ * 15) / 10,
        }
    }
}

/// Percussion hit on an 8th-note party groove step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PartyPerc {
    Hat,
    Clap,
}

impl PartyPerc {
    const fn gain(self) -> i32 {
        match self {
            Self::Hat => 6,
            Self::Clap => 12,
        }
    }
}

/// Single step of a 16-step Rhine party-boat dance track.
#[derive(Clone, Copy)]
struct PartyStep {
    lead_hz: u16,
    bass_hz: u16,
    chord_hz: [u16; 3],
    kick: bool,
    perc: PartyPerc,
}

impl PartyStep {
    const fn new(
        lead_hz: u16,
        bass_hz: u16,
        chord_hz: [u16; 3],
        kick: bool,
        perc: PartyPerc,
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

/// Rotating party-boat dance track.
struct RhineTrack {
    steps: [PartyStep; PATTERN_STEPS],
}

/// Two upbeat Rhineland summer-party & evening-cruise dance grooves:
/// 0: *Rhein-Sommer Groove* (bright C major / F major / G major / A minor summer dance)
/// 1: *Abend-Boot Disco* (warm G major / E minor / C major / D major sunset cruise disco)
const TRACKS: [RhineTrack; RHINE_TRACK_COUNT] = [
    RhineTrack {
        steps: [
            PartyStep::new(523, 131, [262, 330, 392], true, PartyPerc::Hat),
            PartyStep::new(659, 131, [262, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(784, 196, [262, 330, 392], true, PartyPerc::Clap),
            PartyStep::new(659, 131, [262, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(698, 175, [262, 349, 440], true, PartyPerc::Hat),
            PartyStep::new(880, 175, [262, 349, 440], false, PartyPerc::Hat),
            PartyStep::new(784, 175, [262, 349, 440], true, PartyPerc::Clap),
            PartyStep::new(698, 175, [262, 349, 440], false, PartyPerc::Hat),
            PartyStep::new(784, 196, [294, 392, 494], true, PartyPerc::Hat),
            PartyStep::new(988, 196, [294, 392, 494], false, PartyPerc::Hat),
            PartyStep::new(880, 196, [294, 392, 494], true, PartyPerc::Clap),
            PartyStep::new(784, 196, [294, 392, 494], false, PartyPerc::Hat),
            PartyStep::new(659, 110, [220, 262, 330], true, PartyPerc::Hat),
            PartyStep::new(784, 110, [220, 262, 330], false, PartyPerc::Hat),
            PartyStep::new(659, 165, [220, 262, 330], true, PartyPerc::Clap),
            PartyStep::new(587, 196, [294, 392, 494], false, PartyPerc::Hat),
        ],
    },
    RhineTrack {
        steps: [
            PartyStep::new(587, 98, [196, 247, 294], true, PartyPerc::Hat),
            PartyStep::new(784, 98, [196, 247, 294], false, PartyPerc::Hat),
            PartyStep::new(880, 147, [196, 247, 294], true, PartyPerc::Clap),
            PartyStep::new(784, 98, [196, 247, 294], false, PartyPerc::Hat),
            PartyStep::new(659, 165, [247, 330, 392], true, PartyPerc::Hat),
            PartyStep::new(784, 165, [247, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(659, 165, [247, 330, 392], true, PartyPerc::Clap),
            PartyStep::new(587, 165, [247, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(523, 131, [262, 330, 392], true, PartyPerc::Hat),
            PartyStep::new(659, 131, [262, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(784, 131, [262, 330, 392], true, PartyPerc::Clap),
            PartyStep::new(659, 131, [262, 330, 392], false, PartyPerc::Hat),
            PartyStep::new(587, 147, [294, 370, 440], true, PartyPerc::Hat),
            PartyStep::new(740, 147, [294, 370, 440], false, PartyPerc::Hat),
            PartyStep::new(880, 147, [294, 370, 440], true, PartyPerc::Clap),
            PartyStep::new(740, 147, [294, 370, 440], false, PartyPerc::Hat),
        ],
    },
];

/// Active one-shot nautical sound effect state.
#[derive(Clone, Copy, Debug)]
struct ActiveFx {
    kind: RhineFxKind,
    remaining: u32,
    duration: u32,
    pan: StereoPan,
    phase_a: u32,
    phase_b: u32,
}

impl ActiveFx {
    const fn start(kind: RhineFxKind, pan: StereoPan) -> Self {
        let duration = kind.duration_samples();
        Self {
            kind,
            remaining: duration,
            duration,
            pan,
            phase_a: 0,
            phase_b: 0,
        }
    }

    fn next_stereo(&mut self) -> [i32; 2] {
        if self.remaining == 0 {
            return [0, 0];
        }
        let elapsed = self.duration - self.remaining;
        let rem = self.remaining;
        self.remaining -= 1;

        let mono = match self.kind {
            RhineFxKind::ShipHornArrive => {
                // Warm dual-tone riverboat foghorn (D3 + F#3) with smooth attack and release.
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(147));
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(185));
                let attack = (elapsed / 24).min(256) as i32;
                let release = ((rem * 256) / (self.duration / 3).max(1)).min(256) as i32;
                let env = attack.min(release);
                let wave = (TABLE_BASS.sample(self.phase_a) * 3
                    + WaveTable::TRI.sample(self.phase_b) * 2)
                    / 5;
                (wave * env * 18) >> 8
            }
            RhineFxKind::DockBell => {
                // Double brass ship's bell ding (880 Hz + 1320 Hz harmonic).
                let half = self.duration / 2;
                let local_elapsed = if elapsed < half {
                    elapsed
                } else {
                    elapsed - half
                };
                let local_rem = half.saturating_sub(local_elapsed);
                let env = ((local_rem * 256) / half.max(1)) as i32;
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(880));
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(1320));
                let bell = (WaveTable::TRI.sample(self.phase_a) * 3
                    + WaveTable::TRI.sample(self.phase_b) * 2)
                    / 5;
                (bell * env * 20) >> 8
            }
            RhineFxKind::ShipHornDepart => {
                // Two short-long farewell blasts of the riverboat horn!
                let first_end = (self.duration * 34) / 100;
                let gap_end = (self.duration * 46) / 100;
                let env = if elapsed < first_end {
                    let a = (elapsed / 16).min(256) as i32;
                    let r = ((first_end - elapsed) / 16).min(256) as i32;
                    a.min(r)
                } else if elapsed < gap_end {
                    0
                } else {
                    let second_el = elapsed - gap_end;
                    let second_rem = self.duration - elapsed;
                    let a = (second_el / 16).min(256) as i32;
                    let r = (second_rem / 24).min(256) as i32;
                    a.min(r)
                };
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(156));
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(196));
                let wave = (TABLE_BASS.sample(self.phase_a) * 3
                    + WaveTable::TRI.sample(self.phase_b) * 2)
                    / 5;
                (wave * env * 17) >> 8
            }
        };

        self.pan.apply(mono)
    }
}

/// Zero-heap `48 kHz` stereo party-boat & Rhine river synthesizer.
#[derive(Clone, Copy, Debug)]
pub(super) struct RhineAudioSynth {
    track_idx: usize,
    step_idx: usize,
    repeat_count: u8,
    step_samples_left: u32,
    party_energy: u8,
    party_pan: StereoPan,
    lead_phase: u32,
    lead_inc: u32,
    lead_env: u32,
    bass_phase: u32,
    bass_inc: u32,
    bass_env: u32,
    chord_phases: [u32; 3],
    chord_incs: [u32; 3],
    kick: KickVoice,
    perc_remaining: u32,
    perc_gain: i32,
    water_lpf_l: i32,
    water_lpf_r: i32,
    water_lfo_phase: u32,
    rng: Rng32,
    fx: Option<ActiveFx>,
}

impl RhineAudioSynth {
    pub(super) const fn with_track(track_idx: usize) -> Self {
        Self {
            track_idx: track_idx % RHINE_TRACK_COUNT,
            step_idx: 0,
            repeat_count: 0,
            step_samples_left: 0,
            party_energy: 180,
            party_pan: StereoPan::clamped(128),
            lead_phase: 0,
            lead_inc: 0,
            lead_env: 0,
            bass_phase: 0,
            bass_inc: 0,
            bass_env: 0,
            chord_phases: [0; 3],
            chord_incs: [0; 3],
            kick: KickVoice::new(KICK_SAMPLES, 50, 96),
            perc_remaining: 0,
            perc_gain: 0,
            water_lpf_l: 0,
            water_lpf_r: 0,
            water_lfo_phase: 0,
            rng: Rng32::new(0x5248_11EE),
            fx: None,
        }
    }

    /// Sets live party-boat music intensity (`0` = river ambience only, `255` = full deck party)
    /// and stereo pan matching the boat's current position along the Rhine.
    pub(super) fn set_party_mix(&mut self, energy: u8, pan: StereoPan) {
        self.party_energy = energy;
        self.party_pan = pan;
    }

    /// Triggers a one-shot stereo nautical FX (riverboat horn or brass docking bell).
    pub(super) fn trigger_fx(&mut self, kind: RhineFxKind, pan: StereoPan) {
        self.fx = Some(ActiveFx::start(kind, pan));
    }

    fn advance_step(&mut self) {
        let track = &TRACKS[self.track_idx];
        let step = track.steps[self.step_idx];

        self.lead_inc = freq_to_inc(step.lead_hz);
        self.lead_env = LEAD_DECAY_SAMPLES;
        self.bass_inc = freq_to_inc(step.bass_hz);
        self.bass_env = BASS_DECAY_SAMPLES;
        for i in 0..3 {
            self.chord_incs[i] = freq_to_inc(step.chord_hz[i]);
        }
        if step.kick {
            self.kick.trigger();
        }
        let perc_gain = step.perc.gain();
        if perc_gain > 0 {
            self.perc_remaining = PERC_SAMPLES;
            self.perc_gain = perc_gain;
        }

        self.step_idx += 1;
        if self.step_idx >= PATTERN_STEPS {
            self.step_idx = 0;
            self.repeat_count += 1;
            if self.repeat_count >= REPEATS_PER_TRACK {
                self.repeat_count = 0;
                self.track_idx = (self.track_idx + 1) % RHINE_TRACK_COUNT;
            }
        }
        self.step_samples_left = STEP_SAMPLES;
    }
}

impl AudioSource for RhineAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            if self.step_samples_left == 0 {
                self.advance_step();
            }
            self.step_samples_left -= 1;

            // Gentle continuous Rhine river lapping ambience (soft low-passed stereo noise).
            self.water_lfo_phase = self.water_lfo_phase.wrapping_add(24_000);
            let wave_swell = 140 + (WaveTable::TRI.sample(self.water_lfo_phase) / 2);
            let raw_l = self.rng.next_noise_i32() >> 7;
            let raw_r = self.rng.next_noise_i32() >> 7;
            self.water_lpf_l = (self.water_lpf_l * 15 + raw_l) >> 4;
            self.water_lpf_r = (self.water_lpf_r * 15 + raw_r) >> 4;
            let mut left = (self.water_lpf_l * wave_swell) >> 7;
            let mut right = (self.water_lpf_r * wave_swell) >> 7;

            // Party-boat dance music (scaled by boat proximity / docking state).
            let energy = i32::from(self.party_energy);
            let kick = self.kick.next_sample(34);

            let lead = if self.lead_env > 0 {
                self.lead_env -= 1;
                self.lead_phase = self.lead_phase.wrapping_add(self.lead_inc);
                let env = ((self.lead_env * 256) / LEAD_DECAY_SAMPLES) as i32;
                (TABLE_LEAD.sample(self.lead_phase) * env * 18) >> 8
            } else {
                0
            };

            let bass = if self.bass_env > 0 {
                self.bass_env -= 1;
                self.bass_phase = self.bass_phase.wrapping_add(self.bass_inc);
                let env = ((self.bass_env * 256) / BASS_DECAY_SAMPLES) as i32;
                (TABLE_BASS.sample(self.bass_phase) * env * 22) >> 8
            } else {
                0
            };

            let mut pad = 0i32;
            for i in 0..3 {
                self.chord_phases[i] = self.chord_phases[i].wrapping_add(self.chord_incs[i]);
                pad += WaveTable::TRI.sample(self.chord_phases[i]);
            }
            let pad_sig = pad * 4;

            let perc = if self.perc_remaining > 0 {
                self.perc_remaining -= 1;
                let env = ((self.perc_remaining * 256) / PERC_SAMPLES) as i32;
                let n = self.rng.next_noise_i32() >> 8;
                (n * env * self.perc_gain) >> 8
            } else {
                0
            };

            if energy > 0 {
                let mono_party = ((kick + lead + bass + pad_sig + perc) * energy) >> 8;
                let [pl, pr] = self.party_pan.apply(mono_party);
                left += pl;
                right += pr;
            }

            if let Some(mut fx) = self.fx {
                let [fl, fr] = fx.next_stereo();
                left += fl;
                right += fr;
                self.fx = if fx.remaining > 0 { Some(fx) } else { None };
            }

            *frame = StereoSample::new(left, right).clamp_i16();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rhine_party_synth_emits_audible_stereo_music_and_nautical_fx() {
        let mut synth = RhineAudioSynth::with_track(0);
        synth.set_party_mix(255, StereoPan::clamped(128));
        synth.trigger_fx(RhineFxKind::ShipHornArrive, StereoPan::clamped(180));

        let mut pcm = [[0i16; 2]; 512];
        synth.mix_stereo_i16(&mut pcm);
        let peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_000,
            "Rhine party-boat synth and ship horn must be clearly audible (peak={peak})"
        );

        // Even with party energy at 0 (ship away), river ambience stays subtly alive.
        synth.set_party_mix(0, StereoPan::clamped(128));
        synth.trigger_fx(RhineFxKind::DockBell, StereoPan::clamped(128));
        synth.mix_stereo_i16(&mut pcm);
        let bell_peak = pcm
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            bell_peak > 400,
            "docking bell chime must be audible (peak={bell_peak})"
        );
    }
}
