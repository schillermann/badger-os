//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap U-Bahn station party boombox &
//! railway soundscape synthesizer (`48 kHz` stereo PCM) for the Badger Arcade Subway screensaver:
//! - Two rotating underground electro-funk / breakdance boombox grooves (`U1 Electro Bounce` &
//!   `Midnight Platform Funk`) whose level fades smoothly with platform party activity
//! - Subtle underground station tunnel ambience & fluorescent hum when the platform is briefly empty
//! - Authentic stereo subway FX: arriving train rail rumble & air brakes, three-tone U-Bahn door
//!   chime, railway attendant dispatch whistle + door-close beeps, and electric traction-motor
//!   departure whine sweeping into the right tunnel.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use super::super::dsp::{freq_to_inc, KickVoice, StereoPan, StereoSample, WaveTable};
use super::super::particles::Rng32;

/// Number of rotating underground boombox grooves.
pub(super) const SUBWAY_TRACK_COUNT: usize = 2;

/// Number of 8th-note steps per groove loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Number of loop passes before rotating to the next boombox groove.
const REPEATS_PER_TRACK: u8 = 2;

/// Step duration (`240 ms` -> ~125 BPM punchy underground electro-funk tempo).
const STEP_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 240) / 1_000;

/// Kick drum voice duration (`110 ms`).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 110) / 1_000;

/// Snare / clap / hi-hat duration (`60 ms`).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 60) / 1_000;

/// Funky clav / synth-lead note decay (`210 ms`).
const LEAD_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 210) / 1_000;

/// Punchy electro bass note decay (`220 ms`).
const BASS_DECAY_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 220) / 1_000;

/// 32-entry bright retro boombox pulse wavetable (`-92..=92`).
const WAVE_FUNK_PULSE: [i16; 32] = [
    92, 92, 92, 92, 92, 92, 92, 92, 92, 92, -46, -46, -46, -46, -46, -46, -46, -46, -46, -46, -46,
    -46, -46, -46, -46, -46, -46, -46, -46, -46, -46, -46,
];

/// 32-entry gritty underground electro-bass sawtooth wavetable (`-96..=96`).
const WAVE_BASS_SAW: [i16; 32] = [
    -96, -90, -84, -78, -72, -66, -60, -54, -48, -42, -36, -30, -24, -18, -12, -6, 0, 6, 12, 18,
    24, 30, 36, 42, 48, 54, 60, 66, 72, 78, 84, 96,
];

const TABLE_FUNK_PULSE: WaveTable = WaveTable::new(&WAVE_FUNK_PULSE);
const TABLE_BASS_SAW: WaveTable = WaveTable::new(&WAVE_BASS_SAW);

/// One-shot stereo subway station sound effect triggered by [`super::SubwayScene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SubwayFxKind {
    /// U-Bahn train rolling in from the left tunnel with rail clatter and pneumatic brake hiss.
    TrainArrive,
    /// Iconic three-tone German U-Bahn door-opening station chime.
    DoorChime,
    /// Railway attendant (*Bahnbediensteter*) departure whistle & door-close warning beeps.
    DispatchWhistle,
    /// Electric traction motor inverter whine + accelerating rail whoosh into the right tunnel.
    TrainDepart,
}

impl SubwayFxKind {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::TrainArrive => (AUDIO_SAMPLE_RATE_HZ * 24) / 10,
            Self::DoorChime => (AUDIO_SAMPLE_RATE_HZ * 72) / 100,
            Self::DispatchWhistle => (AUDIO_SAMPLE_RATE_HZ * 85) / 100,
            Self::TrainDepart => (AUDIO_SAMPLE_RATE_HZ * 25) / 10,
        }
    }
}

/// Percussion hit on an 8th-note boombox groove step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroovePerc {
    None,
    Hat,
    Clap,
}

impl GroovePerc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::Hat => 7,
            Self::Clap => 13,
        }
    }
}

/// Single step of a 16-step underground boombox groove.
#[derive(Clone, Copy)]
struct GrooveStep {
    lead_hz: u16,
    bass_hz: u16,
    kick: bool,
    perc: GroovePerc,
}

impl GrooveStep {
    const fn new(lead_hz: u16, bass_hz: u16, kick: bool, perc: GroovePerc) -> Self {
        Self {
            lead_hz,
            bass_hz,
            kick,
            perc,
        }
    }
}

// Note frequencies (Hz) for groovy minor electro-funk platform tracks:
const C2: u16 = 65;
const D2: u16 = 73;
const EB2: u16 = 78;
const E2: u16 = 82;
const F2: u16 = 87;
const G2: u16 = 98;
const A2: u16 = 110;
const BB2: u16 = 117;
const B2: u16 = 123;
const C3: u16 = 131;
const D3: u16 = 147;
const E3: u16 = 165;
const G3: u16 = 196;

const C4: u16 = 262;
const D4: u16 = 294;
const EB4: u16 = 311;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const A4: u16 = 440;
const BB4: u16 = 466;
const B4: u16 = 494;
const C5: u16 = 523;
const D5: u16 = 587;
const E5: u16 = 659;

/// Track 0: "U1 Electro Bounce" (E minor underground breakdance groove).
const TRACK_U1_BOUNCE: [GrooveStep; PATTERN_STEPS] = [
    GrooveStep::new(E4, E2, true, GroovePerc::None),
    GrooveStep::new(G4, E3, false, GroovePerc::Hat),
    GrooveStep::new(B4, E2, true, GroovePerc::Clap),
    GrooveStep::new(0, D3, false, GroovePerc::Hat),
    GrooveStep::new(A4, G2, true, GroovePerc::None),
    GrooveStep::new(G4, G3, false, GroovePerc::Hat),
    GrooveStep::new(E4, A2, true, GroovePerc::Clap),
    GrooveStep::new(D4, G2, false, GroovePerc::Hat),
    GrooveStep::new(E4, C2, true, GroovePerc::None),
    GrooveStep::new(G4, C3, false, GroovePerc::Hat),
    GrooveStep::new(B4, C2, true, GroovePerc::Clap),
    GrooveStep::new(D5, B2, false, GroovePerc::Hat),
    GrooveStep::new(E5, D2, true, GroovePerc::None),
    GrooveStep::new(D5, D3, false, GroovePerc::Hat),
    GrooveStep::new(B4, B2, true, GroovePerc::Clap),
    GrooveStep::new(G4, E2, false, GroovePerc::Hat),
];

/// Track 1: "Midnight Platform Funk" (C minor bouncy electro-funk).
const TRACK_PLATFORM_FUNK: [GrooveStep; PATTERN_STEPS] = [
    GrooveStep::new(C4, C2, true, GroovePerc::None),
    GrooveStep::new(EB4, C3, false, GroovePerc::Hat),
    GrooveStep::new(G4, C2, true, GroovePerc::Clap),
    GrooveStep::new(BB4, BB2, false, GroovePerc::Hat),
    GrooveStep::new(C5, F2, true, GroovePerc::None),
    GrooveStep::new(BB4, C3, false, GroovePerc::Hat),
    GrooveStep::new(G4, F2, true, GroovePerc::Clap),
    GrooveStep::new(F4, EB2, false, GroovePerc::Hat),
    GrooveStep::new(EB4, EB2, true, GroovePerc::None),
    GrooveStep::new(G4, BB2, false, GroovePerc::Hat),
    GrooveStep::new(BB4, G2, true, GroovePerc::Clap),
    GrooveStep::new(G4, G3, false, GroovePerc::Hat),
    GrooveStep::new(F4, F2, true, GroovePerc::None),
    GrooveStep::new(EB4, G2, false, GroovePerc::Hat),
    GrooveStep::new(D4, G2, true, GroovePerc::Clap),
    GrooveStep::new(G4, B2, false, GroovePerc::Hat),
];

const SUBWAY_TRACKS: [&[GrooveStep; PATTERN_STEPS]; SUBWAY_TRACK_COUNT] =
    [&TRACK_U1_BOUNCE, &TRACK_PLATFORM_FUNK];

/// Active one-shot stereo subway station FX voice.
#[derive(Clone, Copy, Debug)]
struct ActiveSubwayFx {
    kind: SubwayFxKind,
    pan: StereoPan,
    age: u32,
    duration: u32,
    phase_a: u32,
    phase_b: u32,
    lp_state: i32,
}

impl ActiveSubwayFx {
    fn start(kind: SubwayFxKind, pan: StereoPan) -> Self {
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
        let dur = self.duration.max(1);
        let progress = ((u64::from(self.age) * 256) / u64::from(dur)) as u32;
        let rem = dur.saturating_sub(self.age);
        let env = ((u64::from(rem) * 256) / u64::from(dur)) as i32;
        self.age += 1;

        match self.kind {
            SubwayFxKind::TrainArrive => {
                // Train enters from left (pan 24) and brakes into center-right (pan 152).
                let pan = StereoPan::clamped((24 + (progress * 128) / 256) as u16);

                // Deep tunnel rumble + decelerating rail-joint clacks.
                let noise = rng.next_noise_i32() >> 4;
                self.lp_state += (noise - self.lp_state) >> 4;

                let rumble_hz = (95u32.saturating_sub((progress * 45) / 256)).max(42) as u16;
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(rumble_hz));
                let rumble = (WaveTable::TRI.sample(self.phase_a) * 14) >> 4;

                // Soft pneumatic brake hiss during the final third of braking.
                let brake = if progress > 160 {
                    let hiss_env = (progress - 160) as i32;
                    let high_noise = (rng.next_noise_i32() >> 6) - (self.lp_state >> 2);
                    (high_noise * hiss_env) >> 7
                } else {
                    0
                };

                let fade_in = (progress.min(48) * 256 / 48) as i32;
                let amp = (fade_in * env) >> 8;
                let mono = (((self.lp_state * 3) + rumble + brake) * amp) >> 8;
                Some(pan.apply(mono))
            }
            SubwayFxKind::DoorChime => {
                // Classic three-tone U-Bahn station chime: G5 (784) -> E5 (659) -> C5 (523).
                let third = dur / 3;
                let (hz, local_age) = if self.age < third {
                    (784u16, self.age)
                } else if self.age < third * 2 {
                    (659u16, self.age - third)
                } else {
                    (523u16, self.age - third * 2)
                };
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(hz));
                self.phase_b = self.phase_b.wrapping_add(freq_to_inc(hz.saturating_mul(2)));
                let local_rem = third.saturating_sub(local_age);
                let note_env = ((u64::from(local_rem) * 256) / u64::from(third.max(1))) as i32;
                let bell = WaveTable::TRI.sample(self.phase_a)
                    + (WaveTable::TRI.sample(self.phase_b) >> 2);
                let mono = (bell * note_env * 20) >> 8;
                Some(self.pan.apply(mono))
            }
            SubwayFxKind::DispatchWhistle => {
                // Crisp railway attendant whistle trill (first 45%) + door-close beeps (last 55%).
                let split = (dur * 45) / 100;
                if self.age < split {
                    let trill = if ((self.age / 900) & 1) == 0 {
                        2_420u16
                    } else {
                        2_560u16
                    };
                    self.phase_a = self.phase_a.wrapping_add(freq_to_inc(trill));
                    let w_rem = split.saturating_sub(self.age);
                    let w_env = ((u64::from(w_rem) * 256) / u64::from(split.max(1))) as i32;
                    let breath = rng.next_noise_i32() >> 8;
                    let whistle = WaveTable::TRI.sample(self.phase_a) + breath;
                    let mono = (whistle * w_env * 18) >> 8;
                    Some(self.pan.apply(mono))
                } else {
                    // Three crisp door-closing warning beeps centered at the train doors.
                    let local = self.age - split;
                    let beep_on = ((local / 3_600) & 1) == 0;
                    if beep_on {
                        self.phase_b = self.phase_b.wrapping_add(freq_to_inc(920));
                        let tone = WaveTable::TRI.sample(self.phase_b);
                        let mono = (tone * 14) >> 1;
                        Some(StereoPan::clamped(128).apply(mono))
                    } else {
                        Some([0, 0])
                    }
                }
            }
            SubwayFxKind::TrainDepart => {
                // Sweeps from center-left (pan 110) out into the right tunnel (pan 252).
                let pan = StereoPan::clamped((110 + (progress * 142) / 256) as u16);

                // Iconic German U-Bahn electric traction inverter whine climbing in pitch!
                let motor_hz = (135 + (progress * 360) / 256) as u16;
                self.phase_a = self.phase_a.wrapping_add(freq_to_inc(motor_hz));
                self.phase_b = self
                    .phase_b
                    .wrapping_add(freq_to_inc(motor_hz.saturating_mul(2)));

                let motor = WaveTable::TRI.sample(self.phase_a)
                    + (WaveTable::TRI.sample(self.phase_b) >> 2);

                let noise = rng.next_noise_i32() >> 4;
                self.lp_state += (noise - self.lp_state) >> 3;

                let swell = if progress < 64 {
                    (progress * 4) as i32
                } else {
                    env
                };
                let mono = ((motor * 12 + self.lp_state * 3) * swell) >> 8;
                Some(pan.apply(mono))
            }
        }
    }
}

/// Hardware-blind, zero-heap stereo synthesizer for the U-Bahn Station Party screensaver.
#[derive(Clone, Copy, Debug)]
pub(super) struct SubwayAudioSynth {
    track_idx: usize,
    step_idx: usize,
    track_repeat: u8,
    step_countdown: u32,

    /// Target boombox party energy (`0` = empty platform, `255` = full party).
    party_energy: u8,
    /// Smoothed boombox gain (`0..=255`) avoiding clicks during phase transitions.
    smooth_energy: u16,

    kick: KickVoice,
    lead_phase: u32,
    lead_inc: u32,
    lead_env: u32,
    bass_phase: u32,
    bass_inc: u32,
    bass_env: u32,

    perc_kind: GroovePerc,
    perc_remaining: u32,

    /// Subtle underground station tunnel hum & distant ventilation bed.
    hum_phase: u32,
    ambience_lp: i32,

    fx: Option<ActiveSubwayFx>,
    rng: Rng32,
}

impl SubwayAudioSynth {
    /// Constructs the U-Bahn party synthesizer starting on `track_idx`.
    #[must_use]
    pub(super) const fn with_track(track_idx: usize) -> Self {
        let pick = track_idx % SUBWAY_TRACK_COUNT;
        Self {
            track_idx: pick,
            step_idx: 0,
            track_repeat: 0,
            step_countdown: 1,
            party_energy: 255,
            smooth_energy: 255,
            kick: KickVoice::new(KICK_SAMPLES, 48, 128),
            lead_phase: 0,
            lead_inc: 0,
            lead_env: 0,
            bass_phase: 0,
            bass_inc: 0,
            bass_env: 0,
            perc_kind: GroovePerc::None,
            perc_remaining: 0,
            hum_phase: 0,
            ambience_lp: 0,
            fx: None,
            rng: Rng32::new(0x0B4A_1001u32.wrapping_add(pick as u32)),
        }
    }

    /// Updates the target boombox energy (`0` = quiet empty platform, `255` = lively party).
    pub(super) fn set_party_energy(&mut self, energy: u8) {
        self.party_energy = energy;
    }

    /// Triggers a one-shot stereo U-Bahn station FX event.
    pub(super) fn trigger_fx(&mut self, kind: SubwayFxKind, pan: StereoPan) {
        self.fx = Some(ActiveSubwayFx::start(kind, pan));
    }

    fn advance_step(&mut self) {
        let track = SUBWAY_TRACKS[self.track_idx];
        let step = track[self.step_idx];

        if step.kick {
            self.kick.trigger();
        }
        if step.lead_hz > 0 {
            self.lead_inc = freq_to_inc(step.lead_hz);
            self.lead_env = LEAD_DECAY_SAMPLES;
        }
        if step.bass_hz > 0 {
            self.bass_inc = freq_to_inc(step.bass_hz);
            self.bass_env = BASS_DECAY_SAMPLES;
        }
        if step.perc != GroovePerc::None {
            self.perc_kind = step.perc;
            self.perc_remaining = PERC_SAMPLES;
        }

        self.step_idx += 1;
        if self.step_idx >= PATTERN_STEPS {
            self.step_idx = 0;
            self.track_repeat += 1;
            if self.track_repeat >= REPEATS_PER_TRACK {
                self.track_repeat = 0;
                self.track_idx = (self.track_idx + 1) % SUBWAY_TRACK_COUNT;
            }
        }
    }
}

impl AudioSource for SubwayAudioSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for sample in out.iter_mut() {
            if self.step_countdown <= 1 {
                self.advance_step();
                self.step_countdown = STEP_SAMPLES;
            } else {
                self.step_countdown -= 1;
            }

            // Smoothly slew boombox energy toward target so transitions never pop or click.
            let target = u16::from(self.party_energy);
            if self.smooth_energy < target {
                self.smooth_energy += 1;
            } else if self.smooth_energy > target {
                self.smooth_energy -= 1;
            }
            let energy = i32::from(self.smooth_energy);

            // Boombox groove synthesis (scaled by live platform party energy).
            let kick = self.kick.next_sample(34);

            let lead = if self.lead_env > 0 && self.lead_inc != 0 {
                let env = ((self.lead_env * 256) / LEAD_DECAY_SAMPLES.max(1)) as i32;
                self.lead_env -= 1;
                self.lead_phase = self.lead_phase.wrapping_add(self.lead_inc);
                (TABLE_FUNK_PULSE.sample(self.lead_phase) * env * 14) >> 8
            } else {
                0
            };

            let bass = if self.bass_env > 0 && self.bass_inc != 0 {
                let env = ((self.bass_env * 256) / BASS_DECAY_SAMPLES.max(1)) as i32;
                self.bass_env -= 1;
                self.bass_phase = self.bass_phase.wrapping_add(self.bass_inc);
                (TABLE_BASS_SAW.sample(self.bass_phase) * env * 18) >> 8
            } else {
                0
            };

            let perc = if self.perc_remaining > 0 {
                let env = ((self.perc_remaining * 256) / PERC_SAMPLES.max(1)) as i32;
                self.perc_remaining -= 1;
                let n = self.rng.next_noise_i32() >> 6;
                (n * env * self.perc_kind.gain()) >> 8
            } else {
                0
            };

            let boombox_l = ((kick + bass + ((lead * 9) >> 3) + ((perc * 7) >> 3)) * energy) >> 8;
            let boombox_r = ((kick + bass + ((lead * 7) >> 3) + ((perc * 9) >> 3)) * energy) >> 8;

            // Subtle underground station tunnel hum & air bed (always gently present).
            self.hum_phase = self.hum_phase.wrapping_add(freq_to_inc(58));
            let hum = WaveTable::TRI.sample(self.hum_phase) >> 1;
            let raw_air = self.rng.next_noise_i32() >> 7;
            self.ambience_lp += (raw_air - self.ambience_lp) >> 4;
            let station_bed = hum + self.ambience_lp;

            let mut left = boombox_l + station_bed;
            let mut right = boombox_r + station_bed;

            if let Some(mut active_fx) = self.fx {
                if let Some([fx_l, fx_r]) = active_fx.next_stereo(&mut self.rng) {
                    left += fx_l;
                    right += fx_r;
                    self.fx = Some(active_fx);
                } else {
                    self.fx = None;
                }
            }

            *sample = StereoSample::new(left, right).clamp_i16();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subway_synth_plays_boombox_groove_rotates_tracks_and_renders_all_station_fx() {
        let mut synth = SubwayAudioSynth::with_track(0);
        let mut pcm = [[0i16; 2]; 512];
        let mut peak = 0u16;
        let mut saw_track_rotation = false;

        for _ in 0..800 {
            synth.mix_stereo_i16(&mut pcm);
            for &[l, r] in &pcm {
                peak = peak.max(l.unsigned_abs()).max(r.unsigned_abs());
            }
            if synth.track_idx == 1 {
                saw_track_rotation = true;
            }
        }
        assert!(peak > 1_000, "boombox groove must be audible (peak={peak})");
        assert!(
            saw_track_rotation,
            "subway boombox must rotate across underground electro-funk tracks"
        );

        // Verify all four railway FX render audible output even with boombox muted (`energy = 0`).
        synth.set_party_energy(0);
        for _ in 0..16 {
            synth.mix_stereo_i16(&mut pcm);
        }
        for fx in [
            SubwayFxKind::TrainArrive,
            SubwayFxKind::DoorChime,
            SubwayFxKind::DispatchWhistle,
            SubwayFxKind::TrainDepart,
        ] {
            synth.trigger_fx(fx, StereoPan::clamped(180));
            let mut fx_peak = 0u16;
            for _ in 0..16 {
                synth.mix_stereo_i16(&mut pcm);
                for &[l, r] in &pcm {
                    fx_peak = fx_peak.max(l.unsigned_abs()).max(r.unsigned_abs());
                }
            }
            assert!(
                fx_peak > 400,
                "subway station FX {fx:?} must be clearly audible (peak={fx_peak})"
            );
        }
    }
}
