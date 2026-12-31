//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap rooftop festival DJ party music &
//! stage effects synthesizer (`48 kHz` stereo PCM) for the Badger Arcade DJ Party screensaver.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

use crate::screensaver::Rng32;
use crate::screensaver_audio::{freq_to_inc, StereoPan, WAVE_TRI};

/// Number of distinct party tracks the DJ mixes through automatically.
pub(crate) const DJ_TRACK_COUNT: usize = 5;

/// Number of 8th-note steps per party groove loop (`16` steps = 2 bars of 4/4).
const PATTERN_STEPS: usize = 16;

/// Number of pattern repetitions before the DJ mixes into the next party track (`2` = 4 bars).
const REPEATS_PER_TRACK: u8 = 2;

/// Punchy club kick drum duration (~115 ms at `48 kHz`).
const KICK_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 115) / 1000;

/// Snare / clap / hi-hat percussion duration (~65 ms).
const PERC_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 65) / 1000;

/// Chord stab envelope duration (~180 ms).
const STAB_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 18) / 100;

/// Vinyl scratch transition duration (~220 ms) when the DJ cues the next party song.
const SCRATCH_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 22) / 100;

/// Stage effect (CO2 cryo whoosh / party airhorn / confetti pop) duration (~380 ms).
const STAGE_FX_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 38) / 100;

/// 32-entry bright supersaw-like wave table for energetic festival party leads (`-96..=96`).
const WAVE_SAW: [i16; 32] = [
    -96, -90, -84, -78, -72, -66, -60, -54, -48, -42, -36, -30, -24, -18, -12, -6, 0, 6, 12, 18,
    24, 30, 36, 42, 48, 54, 60, 66, 72, 78, 84, 96,
];

/// 32-entry punchy 37.5% pulse wave table for club chord stabs and bass harmonics (`-88..=88`).
const WAVE_CLUB_PULSE: [i16; 32] = [
    88, 88, 88, 88, 88, 88, 88, 88, 88, 88, 88, 88, -56, -56, -56, -56, -56, -56, -56, -56, -56,
    -56, -56, -56, -56, -56, -56, -56, -56, -56, -56, -56,
];

/// Percussion accent triggered on a party step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PartyPerc {
    None,
    ClosedHat,
    OpenHat,
    Clap,
}

impl PartyPerc {
    const fn gain(self) -> i32 {
        match self {
            Self::None => 0,
            Self::ClosedHat => 6,
            Self::OpenHat => 9,
            Self::Clap => 13,
        }
    }
}

/// Single step of a DJ party track pattern.
#[derive(Clone, Copy)]
struct PartyStep {
    lead_hz: u16,
    stab_hz: u16,
    bass_hz: u16,
    kick: bool,
    perc: PartyPerc,
}

impl PartyStep {
    const fn new(lead_hz: u16, stab_hz: u16, bass_hz: u16, kick: bool, perc: PartyPerc) -> Self {
        Self {
            lead_hz,
            stab_hz,
            bass_hz,
            kick,
            perc,
        }
    }
}

/// Definition of one rotating DJ party track.
struct PartyTrack {
    step_samples: u32,
    steps: [PartyStep; PATTERN_STEPS],
}

/// Five distinct rooftop festival party tracks mixed automatically by the DJ:
/// 0. Eurodance Anthem (A minor, ~132 BPM): driving offbeat octave bass & euphoric rave hook
/// 1. Ibiza House Groove (F minor, ~124 BPM): soulful rooftop club stabs & bouncy bass
/// 2. Electro Bounce (D minor, ~128 BPM): punchy festival drop riff & gritty bassline
/// 3. Trance Laser Rave (E minor, ~134 BPM): fast uplifting arpeggiated laser synth
/// 4. Funky Nu-Disco Party (G minor, ~122 BPM): groovy syncopated bass & playful hook
const PARTY_TRACKS: [PartyTrack; DJ_TRACK_COUNT] = [
    // 0. Eurodance Anthem (~132 BPM -> 227 ms per 8th-note step)
    PartyTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 227) / 1000,
        steps: [
            PartyStep::new(440, 220, 110, true, PartyPerc::None),
            PartyStep::new(523, 0, 220, false, PartyPerc::OpenHat),
            PartyStep::new(659, 0, 110, true, PartyPerc::Clap),
            PartyStep::new(587, 0, 220, false, PartyPerc::OpenHat),
            PartyStep::new(523, 175, 87, true, PartyPerc::None),
            PartyStep::new(659, 0, 175, false, PartyPerc::OpenHat),
            PartyStep::new(784, 0, 87, true, PartyPerc::Clap),
            PartyStep::new(659, 0, 175, false, PartyPerc::OpenHat),
            PartyStep::new(523, 262, 131, true, PartyPerc::None),
            PartyStep::new(659, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(784, 0, 131, true, PartyPerc::Clap),
            PartyStep::new(880, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(784, 196, 98, true, PartyPerc::None),
            PartyStep::new(659, 0, 196, false, PartyPerc::OpenHat),
            PartyStep::new(587, 0, 98, true, PartyPerc::Clap),
            PartyStep::new(523, 0, 196, false, PartyPerc::ClosedHat),
        ],
    },
    // 1. Ibiza House Groove (~124 BPM -> 242 ms per 8th-note step)
    PartyTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 242) / 1000,
        steps: [
            PartyStep::new(349, 175, 87, true, PartyPerc::None),
            PartyStep::new(0, 0, 175, false, PartyPerc::ClosedHat),
            PartyStep::new(415, 208, 87, true, PartyPerc::Clap),
            PartyStep::new(523, 0, 175, false, PartyPerc::OpenHat),
            PartyStep::new(466, 0, 104, true, PartyPerc::None),
            PartyStep::new(415, 208, 208, false, PartyPerc::ClosedHat),
            PartyStep::new(349, 0, 104, true, PartyPerc::Clap),
            PartyStep::new(0, 0, 208, false, PartyPerc::OpenHat),
            PartyStep::new(523, 233, 117, true, PartyPerc::None),
            PartyStep::new(587, 0, 233, false, PartyPerc::ClosedHat),
            PartyStep::new(622, 0, 117, true, PartyPerc::Clap),
            PartyStep::new(523, 233, 233, false, PartyPerc::OpenHat),
            PartyStep::new(466, 196, 131, true, PartyPerc::None),
            PartyStep::new(415, 0, 262, false, PartyPerc::ClosedHat),
            PartyStep::new(392, 0, 131, true, PartyPerc::Clap),
            PartyStep::new(466, 0, 262, false, PartyPerc::OpenHat),
        ],
    },
    // 2. Electro Bounce (~128 BPM -> 234 ms per 8th-note step)
    PartyTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 234) / 1000,
        steps: [
            PartyStep::new(587, 147, 73, true, PartyPerc::None),
            PartyStep::new(587, 0, 147, false, PartyPerc::ClosedHat),
            PartyStep::new(698, 0, 73, true, PartyPerc::Clap),
            PartyStep::new(659, 0, 147, false, PartyPerc::OpenHat),
            PartyStep::new(587, 117, 117, true, PartyPerc::None),
            PartyStep::new(440, 0, 233, false, PartyPerc::ClosedHat),
            PartyStep::new(523, 0, 117, true, PartyPerc::Clap),
            PartyStep::new(587, 0, 233, false, PartyPerc::OpenHat),
            PartyStep::new(880, 131, 131, true, PartyPerc::None),
            PartyStep::new(784, 0, 262, false, PartyPerc::ClosedHat),
            PartyStep::new(698, 0, 131, true, PartyPerc::Clap),
            PartyStep::new(659, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(587, 110, 110, true, PartyPerc::None),
            PartyStep::new(659, 0, 220, false, PartyPerc::ClosedHat),
            PartyStep::new(698, 0, 110, true, PartyPerc::Clap),
            PartyStep::new(880, 0, 220, false, PartyPerc::Clap),
        ],
    },
    // 3. Trance Laser Rave (~134 BPM -> 224 ms per 8th-note step)
    PartyTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 224) / 1000,
        steps: [
            PartyStep::new(659, 165, 82, true, PartyPerc::None),
            PartyStep::new(784, 0, 165, false, PartyPerc::OpenHat),
            PartyStep::new(988, 0, 82, true, PartyPerc::Clap),
            PartyStep::new(784, 0, 165, false, PartyPerc::OpenHat),
            PartyStep::new(659, 131, 131, true, PartyPerc::None),
            PartyStep::new(784, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(1047, 0, 131, true, PartyPerc::Clap),
            PartyStep::new(988, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(784, 147, 147, true, PartyPerc::None),
            PartyStep::new(880, 0, 294, false, PartyPerc::OpenHat),
            PartyStep::new(1175, 0, 147, true, PartyPerc::Clap),
            PartyStep::new(988, 0, 294, false, PartyPerc::OpenHat),
            PartyStep::new(880, 123, 123, true, PartyPerc::None),
            PartyStep::new(784, 0, 247, false, PartyPerc::OpenHat),
            PartyStep::new(740, 0, 123, true, PartyPerc::Clap),
            PartyStep::new(659, 0, 247, false, PartyPerc::ClosedHat),
        ],
    },
    // 4. Funky Nu-Disco Party (~122 BPM -> 246 ms per 8th-note step)
    PartyTrack {
        step_samples: (AUDIO_SAMPLE_RATE_HZ * 246) / 1000,
        steps: [
            PartyStep::new(392, 196, 98, true, PartyPerc::None),
            PartyStep::new(466, 0, 196, false, PartyPerc::ClosedHat),
            PartyStep::new(587, 196, 98, true, PartyPerc::Clap),
            PartyStep::new(523, 0, 196, false, PartyPerc::OpenHat),
            PartyStep::new(466, 0, 117, true, PartyPerc::None),
            PartyStep::new(587, 233, 233, false, PartyPerc::ClosedHat),
            PartyStep::new(698, 0, 117, true, PartyPerc::Clap),
            PartyStep::new(587, 0, 233, false, PartyPerc::OpenHat),
            PartyStep::new(523, 262, 131, true, PartyPerc::None),
            PartyStep::new(622, 0, 262, false, PartyPerc::ClosedHat),
            PartyStep::new(784, 0, 131, true, PartyPerc::Clap),
            PartyStep::new(698, 0, 262, false, PartyPerc::OpenHat),
            PartyStep::new(587, 147, 147, true, PartyPerc::None),
            PartyStep::new(523, 0, 294, false, PartyPerc::ClosedHat),
            PartyStep::new(466, 0, 147, true, PartyPerc::Clap),
            PartyStep::new(440, 0, 294, false, PartyPerc::OpenHat),
        ],
    },
];

/// Stage sound effect kind triggered by rooftop party effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StageFxKind {
    /// Twin CO2 cryo jet hiss blasting upward beside the DJ booth.
    CryoWhoosh,
    /// Classic festival DJ airhorn / laser synth riser.
    PartyHorn,
    /// Confetti cannon pop & crowd cheer shimmer.
    ConfettiPop,
}

/// Active stage sound effect voice with stereo pan.
#[derive(Clone, Copy, Debug)]
struct StageFxVoice {
    kind: StageFxKind,
    elapsed: u32,
    phase: u32,
    lp_state: i32,
    pan: StereoPan,
}

impl StageFxVoice {
    const fn start(kind: StageFxKind, pan: StereoPan) -> Self {
        Self {
            kind,
            elapsed: 0,
            phase: 0,
            lp_state: 0,
            pan,
        }
    }

    fn next_stereo(&mut self, noise: i32) -> Option<[i32; 2]> {
        if self.elapsed >= STAGE_FX_SAMPLES {
            return None;
        }
        let t = self.elapsed;
        self.elapsed += 1;
        let rem = STAGE_FX_SAMPLES - t;

        let mono = match self.kind {
            StageFxKind::CryoWhoosh => {
                // High-energy filtered cryo steam hiss with fast attack and smooth fade.
                self.lp_state = (self.lp_state * 3 + noise) >> 2;
                let hp = noise - self.lp_state;
                let attack = (t * 256 / (STAGE_FX_SAMPLES / 8).max(1)).min(256);
                let decay = (rem * 256) / STAGE_FX_SAMPLES;
                let env = (attack * decay) >> 8;
                ((hp >> 5) * env as i32 * 10) >> 8
            }
            StageFxKind::PartyHorn => {
                // Bright rising festival synth horn / laser chime.
                let hz = 420 + ((t * 360) / STAGE_FX_SAMPLES) as u16;
                self.phase = self.phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_SAW[(self.phase >> 27) as usize]);
                let env = (rem * 256) / STAGE_FX_SAMPLES;
                (wave * env as i32 * 16) >> 8
            }
            StageFxKind::ConfettiPop => {
                // Sharp initial cannon pop followed by gentle crowd shimmer.
                let mut sample = 0;
                if t < STAGE_FX_SAMPLES / 12 {
                    let pop_env = ((STAGE_FX_SAMPLES / 12 - t) * 256) / (STAGE_FX_SAMPLES / 12);
                    sample += ((noise >> 4) * pop_env as i32 * 14) >> 8;
                }
                self.lp_state = (self.lp_state * 5 + noise) >> 3;
                let shimmer_env = (rem * 256) / STAGE_FX_SAMPLES;
                sample += ((self.lp_state >> 6) * shimmer_env as i32 * 9) >> 8;
                sample
            }
        };

        Some(self.pan.apply(mono))
    }
}

/// Zero-heap rooftop festival DJ party music & stage effects synthesizer (`48 kHz` stereo).
#[derive(Clone, Copy, Debug)]
pub(crate) struct DjAudioSynth {
    track_index: usize,
    step_index: usize,
    pattern_repeat: u8,
    step_remaining: u32,
    lead_phase_l: u32,
    lead_phase_r: u32,
    stab_phase: u32,
    stab_hz: u16,
    stab_remaining: u32,
    bass_phase: u32,
    kick_phase: u32,
    kick_remaining: u32,
    perc_kind: PartyPerc,
    perc_remaining: u32,
    scratch_phase: u32,
    scratch_remaining: u32,
    noise_rng: Rng32,
    stage_fx: Option<StageFxVoice>,
}

impl DjAudioSynth {
    /// Code-free primary constructor starting on `initial_track`.
    #[must_use]
    pub(crate) const fn with_track(initial_track: usize) -> Self {
        Self {
            track_index: initial_track % DJ_TRACK_COUNT,
            step_index: 0,
            pattern_repeat: 0,
            step_remaining: 0,
            lead_phase_l: 0,
            lead_phase_r: 0,
            stab_phase: 0,
            stab_hz: 220,
            stab_remaining: 0,
            bass_phase: 0,
            kick_phase: 0,
            kick_remaining: 0,
            perc_kind: PartyPerc::None,
            perc_remaining: 0,
            scratch_phase: 0,
            scratch_remaining: 0,
            noise_rng: Rng32::new(0xD15C_0042),
            stage_fx: None,
        }
    }

    /// Currently spinning party track index (`0..DJ_TRACK_COUNT`).
    #[must_use]
    pub(crate) const fn track_index(&self) -> usize {
        self.track_index
    }

    /// Triggers a stereo stage sound effect (CO2 cryo whoosh, party horn, or confetti pop).
    pub(crate) fn trigger_stage_fx(&mut self, kind: StageFxKind, pan: StereoPan) {
        self.stage_fx = Some(StageFxVoice::start(kind, pan));
    }

    #[cfg(test)]
    pub(crate) const fn has_active_stage_fx(&self) -> bool {
        self.stage_fx.is_some()
    }

    fn advance_step(&mut self) {
        let track = &PARTY_TRACKS[self.track_index];
        let step = track.steps[self.step_index];
        self.step_remaining = track.step_samples;
        if step.kick {
            self.kick_remaining = KICK_SAMPLES;
            self.kick_phase = 0;
        }
        if step.stab_hz > 0 {
            self.stab_hz = step.stab_hz;
            self.stab_remaining = STAB_SAMPLES;
            self.stab_phase = 0;
        }
        if step.perc != PartyPerc::None {
            self.perc_kind = step.perc;
            self.perc_remaining = PERC_SAMPLES;
        }
    }

    fn next_stereo_frame(&mut self) -> [i16; 2] {
        if self.step_remaining == 0 {
            self.advance_step();
        }
        let track = &PARTY_TRACKS[self.track_index];
        let step = track.steps[self.step_index];
        let step_len = track.step_samples;
        self.step_remaining -= 1;

        let noise = self.noise_rng.next_noise_i32();
        let mut left: i32 = 0;
        let mut right: i32 = 0;

        // 1. Stereo-widened bright festival lead synth (subtle L/R detune).
        if step.lead_hz > 0 && self.step_remaining > step_len / 6 {
            let lead_r_hz = step.lead_hz.saturating_add(2);
            self.lead_phase_l = self.lead_phase_l.wrapping_add(freq_to_inc(step.lead_hz));
            self.lead_phase_r = self.lead_phase_r.wrapping_add(freq_to_inc(lead_r_hz));
            left += i32::from(WAVE_SAW[(self.lead_phase_l >> 27) as usize]) * 18;
            right += i32::from(WAVE_SAW[(self.lead_phase_r >> 27) as usize]) * 18;
        }

        // 2. Club chord stab accent (root + fifth).
        if self.stab_remaining > 0 {
            let rem = self.stab_remaining;
            self.stab_remaining -= 1;
            self.stab_phase = self.stab_phase.wrapping_add(freq_to_inc(self.stab_hz));
            let env = (rem * 256) / STAB_SAMPLES;
            let wave = i32::from(WAVE_CLUB_PULSE[(self.stab_phase >> 27) as usize]);
            let stab = (wave * env as i32 * 13) >> 8;
            left += stab;
            right += stab;
        }

        // 3. Fat party bassline (warm triangle fundamental + punchy harmonic).
        if step.bass_hz > 0 && self.step_remaining > step_len / 8 {
            self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(step.bass_hz));
            let bass = i32::from(WAVE_TRI[(self.bass_phase >> 27) as usize]) * 24;
            left += bass;
            right += bass;
        }

        // 4. Punchy 4-on-the-floor club kick drum.
        if self.kick_remaining > 0 {
            let rem = self.kick_remaining;
            self.kick_remaining -= 1;
            let hz = 46 + ((114 * rem) / KICK_SAMPLES) as u16;
            self.kick_phase = self.kick_phase.wrapping_add(freq_to_inc(hz));
            let env = (rem * 256) / KICK_SAMPLES;
            let wave = i32::from(WAVE_TRI[(self.kick_phase >> 27) as usize]);
            let kick = (wave * env as i32 * 34) >> 8;
            left += kick;
            right += kick;
        }

        // 5. Crisp clap & hi-hat percussion.
        if self.perc_remaining > 0 {
            let rem = self.perc_remaining;
            self.perc_remaining -= 1;
            let env = (rem * 256) / PERC_SAMPLES;
            let perc = ((noise >> 6) * env as i32 * self.perc_kind.gain()) >> 8;
            left += perc;
            right += perc;
        }

        // 6. DJ vinyl scratch transition when switching between party tracks.
        if self.scratch_remaining > 0 {
            let rem = self.scratch_remaining;
            self.scratch_remaining -= 1;
            let t = SCRATCH_SAMPLES - rem;
            let half = SCRATCH_SAMPLES / 2;
            let sweep = if t < half { t } else { SCRATCH_SAMPLES - t };
            let hz = 220 + ((sweep * 860) / half.max(1)) as u16;
            self.scratch_phase = self.scratch_phase.wrapping_add(freq_to_inc(hz));
            let env = (rem * 256) / SCRATCH_SAMPLES;
            let wave = i32::from(WAVE_SAW[(self.scratch_phase >> 27) as usize]);
            let scratch = (wave * env as i32 * 18) >> 8;
            left += scratch;
            right += (scratch * 3) / 4;
        }

        // 7. Stereo stage FX (CO2 cryo jets, party horn, confetti cannon).
        if let Some(mut fx) = self.stage_fx {
            if let Some([fl, fr]) = fx.next_stereo(noise) {
                left += fl;
                right += fr;
                self.stage_fx = Some(fx);
            } else {
                self.stage_fx = None;
            }
        }

        // Advance sequencer step and mix smoothly into the next party track.
        if self.step_remaining == 0 {
            self.step_index += 1;
            if self.step_index >= PATTERN_STEPS {
                self.step_index = 0;
                self.pattern_repeat += 1;
                if self.pattern_repeat >= REPEATS_PER_TRACK {
                    self.pattern_repeat = 0;
                    self.track_index = (self.track_index + 1) % DJ_TRACK_COUNT;
                    self.scratch_remaining = SCRATCH_SAMPLES;
                    self.scratch_phase = 0;
                }
            }
        }

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }
}

impl AudioSource for DjAudioSynth {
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
    fn dj_rotates_through_all_five_party_tracks_with_vinyl_scratch() {
        let mut synth = DjAudioSynth::with_track(0);
        let mut seen = [false; DJ_TRACK_COUNT];
        let mut saw_scratch = false;
        let mut chunk = [[0i16; 2]; 4_096];
        let chunks = (AUDIO_SAMPLE_RATE_HZ as usize * 48) / chunk.len();

        for _ in 0..chunks {
            seen[synth.track_index()] = true;
            if synth.scratch_remaining > 0 {
                saw_scratch = true;
            }
            synth.mix_stereo_i16(&mut chunk);
        }

        assert!(
            seen.iter().all(|&hit| hit),
            "DJ must mix through all {DJ_TRACK_COUNT} party tracks"
        );
        assert!(
            saw_scratch,
            "DJ must trigger vinyl scratch transition when switching party tracks"
        );
    }

    #[test]
    fn stage_fx_produces_stereo_audible_accent() {
        let mut synth = DjAudioSynth::with_track(1);
        synth.trigger_stage_fx(StageFxKind::PartyHorn, StereoPan::clamped(24));
        assert!(synth.has_active_stage_fx());

        let mut buf = [[0i16; 2]; 1_024];
        synth.mix_stereo_i16(&mut buf);
        let peak = buf
            .iter()
            .map(|&[l, r]| l.unsigned_abs().max(r.unsigned_abs()))
            .max()
            .unwrap_or(0);
        assert!(
            peak > 1_500,
            "party music + stage FX must be clearly audible"
        );
    }
}
