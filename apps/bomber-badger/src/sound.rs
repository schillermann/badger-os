//! Zero-heap, pure `#![no_std]` 16-bit retro SNES-style audio synthesizer for [`crate::BomberBadgerSession`].

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// Soft 2 ms attack ramp (`96` samples at 48 kHz) to prevent DC clicks on tone transitions.
const ATTACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 500;

/// Fast 1 ms attack ramp (`48` samples at 48 kHz) for punchy explosion impact without DC clicks.
const EXPLOSION_ATTACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 1000;

/// Total explosion duration (~520 ms at 48 kHz) for punchy impact + rolling rumble tail.
const EXPLOSION_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 13) / 25;

/// Sub-bass pitch-drop thump duration (~260 ms at 48 kHz).
const EXPLOSION_SUB_SAMPLES: u32 = EXPLOSION_TOTAL_SAMPLES / 2;

/// Brief initial blast punch duration (~30 ms at 48 kHz).
const EXPLOSION_CRACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 33;

/// Duration of each ascending staccato note in the `Hurry Up` tension motif (125 ms at 48 kHz).
const HURRY_UP_STEP_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 8;

/// Total `Hurry Up` sudden-death fanfare duration (1.35 s at 48 kHz: 7 rising steps + climax hold).
const HURRY_UP_TOTAL_SAMPLES: u32 = (AUDIO_SAMPLE_RATE_HZ * 27) / 20;

/// Dramatic minor/diminished ascending `(lead_hz, bass_hz)` note table for the `Hurry Up` fanfare.
const HURRY_UP_NOTES: [(u32, u32); 8] = [
    (294, 73),  // D4 / D2
    (349, 87),  // F4 / F2 (minor 3rd tension)
    (415, 104), // G#4 / G#2 (tritone drama)
    (440, 110), // A4 / A2
    (523, 131), // C5 / C3
    (587, 147), // D5 / D3
    (698, 175), // F5 / F3
    (831, 110), // G#5 climax + A2 tension bass
];

/// 64-entry quarter-wave-symmetric sine table (`[-32767, 32767]`) for clean sub-bass boom.
const SINE_64: [i16; 64] = [
    0, 3212, 6393, 9512, 12539, 15446, 18204, 20787, 23170, 25329, 27245, 28898, 30273, 31356,
    32137, 32609, 32767, 32609, 32137, 31356, 30273, 28898, 27245, 25329, 23170, 20787, 18204,
    15446, 12539, 9512, 6393, 3212, 0, -3212, -6393, -9512, -12539, -15446, -18204, -20787, -23170,
    -25329, -27245, -28898, -30273, -31356, -32137, -32609, -32767, -32609, -32137, -31356, -30273,
    -28898, -27245, -25329, -23170, -20787, -18204, -15446, -12539, -9512, -6393, -3212,
];

/// Sound mute toggle preserved across rounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    Enabled,
    Muted,
}

impl SoundToggle {
    /// Returns `true` when audio output is muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted)
    }

    /// Toggles between [`Self::Enabled`] and [`Self::Muted`].
    #[must_use]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Enabled => Self::Muted,
            Self::Muted => Self::Enabled,
        }
    }
}

/// Priority-ordered sound effect category preventing overlapping/clashing voices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SfxKind {
    BombPlace,
    Kick,
    Spring,
    Warp,
    PowerUp,
    Skull,
    Explosion,
    HurryUp,
    PlayerKo,
    Victory,
}

impl SfxKind {
    /// Higher numbers supersede lower-priority effects instead of layering on top of them.
    const fn priority(self) -> u8 {
        match self {
            Self::BombPlace => 1,
            Self::Kick => 2,
            Self::Spring | Self::Warp => 3,
            Self::PowerUp | Self::Skull => 4,
            Self::Explosion => 5,
            Self::HurryUp | Self::PlayerKo => 6,
            Self::Victory => 7,
        }
    }

    /// Minimum elapsed samples before an equal-priority effect may retrigger (anti-stutter guard).
    const fn min_retrigger_samples(self) -> u32 {
        match self {
            Self::BombPlace | Self::Kick => AUDIO_SAMPLE_RATE_HZ / 20, // 50 ms
            Self::Spring | Self::Warp | Self::PowerUp | Self::Skull => AUDIO_SAMPLE_RATE_HZ / 16, // ~62 ms
            Self::Explosion | Self::HurryUp | Self::PlayerKo => AUDIO_SAMPLE_RATE_HZ / 8, // 125 ms
            Self::Victory => AUDIO_SAMPLE_RATE_HZ / 2,                                    // 500 ms
        }
    }
}

/// Active single-voice one-shot sound effect.
#[derive(Clone, Copy, Debug)]
enum SfxVoice {
    Silent,
    Tone {
        kind: SfxKind,
        freq_hz: u32,
        end_freq_hz: u32,
        elapsed: u32,
        total_samples: u32,
        phase: u32,
    },
    Explosion {
        elapsed: u32,
        total_samples: u32,
        prng: u32,
        sub_phase: u32,
        lp1: i32,
        lp2: i32,
        crack_lp: i32,
    },
    HurryUp {
        elapsed: u32,
        total_samples: u32,
        lead_phase: u32,
        bass_phase: u32,
        lfo_phase: u32,
        lead_lp: i32,
    },
}

impl SfxVoice {
    const fn active_state(&self) -> Option<(SfxKind, u32)> {
        match *self {
            Self::Silent => None,
            Self::Tone { kind, elapsed, .. } => Some((kind, elapsed)),
            Self::Explosion { elapsed, .. } => Some((SfxKind::Explosion, elapsed)),
            Self::HurryUp { elapsed, .. } => Some((SfxKind::HurryUp, elapsed)),
        }
    }

    const fn can_accept(&self, incoming: SfxKind) -> bool {
        let Some((cur_kind, elapsed)) = self.active_state() else {
            return true;
        };
        if incoming.priority() > cur_kind.priority() {
            true
        } else if incoming.priority() < cur_kind.priority() {
            false
        } else {
            elapsed >= cur_kind.min_retrigger_samples()
        }
    }
}

/// Single-voice priority-arbitrated zero-heap retro synthesizer implementing [`AudioSource`] at
/// 48 kHz.
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerSynth {
    toggle: SoundToggle,
    voice: SfxVoice,
}

impl BomberBadgerSynth {
    /// Creates a quiet synth with the given `toggle`.
    #[must_use]
    pub const fn new(toggle: SoundToggle) -> Self {
        Self {
            toggle,
            voice: SfxVoice::Silent,
        }
    }

    /// Current mute preference.
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Flips mute state and silences any active voice when muting.
    pub fn flip_mute(&mut self) {
        self.toggle = self.toggle.flipped();
        if self.toggle.is_muted() {
            self.voice = SfxVoice::Silent;
        }
    }

    /// Immediately silences any currently playing sound effect (e.g. on round transition).
    pub fn silence(&mut self) {
        self.voice = SfxVoice::Silent;
    }

    fn play_tone(&mut self, kind: SfxKind, freq_hz: u32, end_freq_hz: u32, duration_div: u32) {
        if !self.voice.can_accept(kind) {
            return;
        }
        let total = AUDIO_SAMPLE_RATE_HZ / duration_div;
        self.voice = SfxVoice::Tone {
            kind,
            freq_hz,
            end_freq_hz,
            elapsed: 0,
            total_samples: total,
            phase: 0,
        };
    }

    /// Triggers a short "pop/thump" when placing a bomb.
    pub fn play_bomb_place(&mut self) {
        self.play_tone(SfxKind::BombPlace, 320, 150, 14);
    }

    /// Triggers a deep, punchy bomb explosion (pitch-dropping sub-bass boom + sweeping 2-pole
    /// low-pass filtered rumble + brief initial blast crack).
    pub fn play_explosion(&mut self) {
        if !self.voice.can_accept(SfxKind::Explosion) {
            return;
        }
        self.voice = SfxVoice::Explosion {
            elapsed: 0,
            total_samples: EXPLOSION_TOTAL_SAMPLES,
            prng: 0xACE1_BEEF,
            sub_phase: 0,
            lp1: 0,
            lp2: 0,
            crack_lp: 0,
        };
    }

    /// Triggers a bright rising chime on power-up pickup.
    pub fn play_powerup(&mut self) {
        self.play_tone(SfxKind::PowerUp, 520, 1040, 6);
    }

    /// Triggers a descending defeat tone when a player is eliminated.
    pub fn play_player_ko(&mut self) {
        self.play_tone(SfxKind::PlayerKo, 440, 110, 3);
    }

    /// Triggers a cheerful victory tone when a round finishes.
    pub fn play_victory(&mut self) {
        self.play_tone(SfxKind::Victory, 440, 880, 2);
    }

    /// Triggers a springy upward boing when launched by a Jump Zone spring pad.
    pub fn play_spring(&mut self) {
        self.play_tone(SfxKind::Spring, 260, 960, 7);
    }

    /// Triggers a sci-fi warp shimmer when stepping on a Warp Zone teleporter.
    pub fn play_warp(&mut self) {
        self.play_tone(SfxKind::Warp, 880, 330, 8);
    }

    /// Triggers a snappy kick/punch thwack when sliding or punching a bomb.
    pub fn play_kick(&mut self) {
        self.play_tone(SfxKind::Kick, 480, 200, 16);
    }

    /// Triggers an eerie low-pitched warble when picking up a Skull curse.
    pub fn play_skull(&mut self) {
        self.play_tone(SfxKind::Skull, 240, 120, 5);
    }

    /// Triggers a dramatic, tension-building ascending sudden-death alarm fanfare when
    /// `Hurry Up` appears (brassy 25% pulse lead climbing a diminished/minor motif + pounding
    /// sub-bass + vibrating climax hold).
    pub fn play_hurry_up(&mut self) {
        if !self.voice.can_accept(SfxKind::HurryUp) {
            return;
        }
        self.voice = SfxVoice::HurryUp {
            elapsed: 0,
            total_samples: HURRY_UP_TOTAL_SAMPLES,
            lead_phase: 0,
            bass_phase: 0,
            lfo_phase: 0,
            lead_lp: 0,
        };
    }

    fn step_voice(voice: &mut SfxVoice) -> i32 {
        match voice {
            SfxVoice::Silent => 0,
            SfxVoice::Tone {
                freq_hz,
                end_freq_hz,
                elapsed,
                total_samples,
                phase,
                ..
            } => {
                if *total_samples == 0 || *elapsed >= *total_samples {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                let cur_freq = if *end_freq_hz >= *freq_hz {
                    *freq_hz + ((*end_freq_hz - *freq_hz) * *elapsed) / *total_samples
                } else {
                    *freq_hz - ((*freq_hz - *end_freq_hz) * *elapsed) / *total_samples
                };
                let step = (cur_freq.max(40) * 65536) / AUDIO_SAMPLE_RATE_HZ;
                *phase = phase.wrapping_add(step);
                let env = envelope(*elapsed, *total_samples, 4500);
                *elapsed += 1;
                if (*phase & 0x8000) != 0 {
                    env
                } else {
                    -env
                }
            }
            SfxVoice::Explosion {
                elapsed,
                total_samples,
                prng,
                sub_phase,
                lp1,
                lp2,
                crack_lp,
            } => {
                if *total_samples == 0 || *elapsed >= *total_samples {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                let sample = step_explosion(
                    *elapsed,
                    *total_samples,
                    prng,
                    sub_phase,
                    lp1,
                    lp2,
                    crack_lp,
                );
                *elapsed += 1;
                sample
            }
            SfxVoice::HurryUp {
                elapsed,
                total_samples,
                lead_phase,
                bass_phase,
                lfo_phase,
                lead_lp,
            } => {
                if *total_samples == 0 || *elapsed >= *total_samples {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                let sample = step_hurry_up(
                    *elapsed,
                    *total_samples,
                    lead_phase,
                    bass_phase,
                    lfo_phase,
                    lead_lp,
                );
                *elapsed += 1;
                sample
            }
        }
    }
}

impl AudioSource for BomberBadgerSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle.is_muted() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            let sample = Self::step_voice(&mut self.voice)
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            *frame = [sample, sample];
        }
    }
}

const fn envelope(elapsed: u32, total_samples: u32, peak: u32) -> i32 {
    if total_samples == 0 || elapsed >= total_samples {
        return 0;
    }
    let rem = total_samples - elapsed;
    let decayed = ((rem as u64 * peak as u64) / total_samples as u64) as u32;
    if elapsed < ATTACK_SAMPLES {
        ((decayed as u64 * (elapsed + 1) as u64) / ATTACK_SAMPLES as u64) as i32
    } else {
        decayed as i32
    }
}

/// Advances a 32-bit xorshift PRNG and returns signed full-resolution noise in `[-65536, 65535]`.
fn next_white_noise(state: &mut u32) -> i32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    (x as i32) >> 15
}

/// Gentle integer soft-clipper preserving analog-like punch above `±11_000` without harsh digital
/// clipping.
const fn soft_clip(sample: i32) -> i32 {
    const KNEE: i32 = 11_000;
    const CEIL: i32 = 16_000;
    if sample > KNEE {
        let compressed = KNEE + ((sample - KNEE) >> 2);
        if compressed > CEIL {
            CEIL
        } else {
            compressed
        }
    } else if sample < -KNEE {
        let compressed = -KNEE + ((sample + KNEE) >> 2);
        if compressed < -CEIL {
            -CEIL
        } else {
            compressed
        }
    } else {
        sample
    }
}

/// Synthesizes one 48 kHz sample of a layered bomb explosion:
/// 1. Pitch-dropping sine sub-bass boom (`145 Hz -> 36 Hz` over ~260 ms)
/// 2. Sweeping 2-pole low-pass filtered noise rumble (`~1700 Hz -> ~135 Hz` over ~520 ms)
/// 3. Short filtered initial blast crack (~45 ms)
fn step_explosion(
    elapsed: u32,
    total_samples: u32,
    prng: &mut u32,
    sub_phase: &mut u32,
    lp1: &mut i32,
    lp2: &mut i32,
    crack_lp: &mut i32,
) -> i32 {
    let white = next_white_noise(prng);

    // Normalized remaining time and quadratic curve in Q10 (`[0, 1024]`).
    let rem = total_samples - elapsed;
    let rem_q10 = ((rem as u64 * 1024) / total_samples as u64) as u32;
    let curve_q10 = (rem_q10 * rem_q10) >> 10;

    // 1. Cascaded 2-pole low-pass filtered rumble with downward cutoff sweep (~1000 Hz -> ~105 Hz).
    let alpha_q12 = 55 + ((405 * curve_q10) >> 10) as i32;
    *lp1 += ((white - *lp1) * alpha_q12) >> 12;
    *lp2 += ((*lp1 - *lp2) * alpha_q12) >> 12;
    let rumble_env = ((rem_q10 + curve_q10) >> 1) as i32;
    let rumble = (*lp2 * rumble_env) >> 10;

    // 2. Pitch-dropping sine sub-bass boom (145 Hz -> 34 Hz over the first half).
    let sub_bass = if elapsed < EXPLOSION_SUB_SAMPLES {
        let sub_rem = EXPLOSION_SUB_SAMPLES - elapsed;
        let sub_rem_q10 = ((sub_rem as u64 * 1024) / EXPLOSION_SUB_SAMPLES as u64) as u32;
        let sub_curve_q10 = (sub_rem_q10 * sub_rem_q10) >> 10;
        let sub_freq = 34 + ((111 * sub_curve_q10) >> 10);
        let phase_step = (((sub_freq as u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32;
        *sub_phase = sub_phase.wrapping_add(phase_step);
        let idx = ((*sub_phase >> 18) & 63) as usize;
        let sine = i32::from(SINE_64[idx]);
        let sub_env = ((8200 * sub_curve_q10) >> 10) as i32;
        (sine * sub_env) >> 15
    } else {
        0
    };

    // 3. Brief initial blast punch (~1500 Hz 1-pole LPF, fast quadratic decay over ~30 ms).
    let crack = if elapsed < EXPLOSION_CRACK_SAMPLES {
        *crack_lp += ((white - *crack_lp) * 650) >> 12;
        let c_rem = EXPLOSION_CRACK_SAMPLES - elapsed;
        let c_rem_q10 = ((c_rem as u64 * 1024) / EXPLOSION_CRACK_SAMPLES as u64) as u32;
        let c_curve_q10 = ((c_rem_q10 * c_rem_q10) >> 10) as i32;
        (*crack_lp * c_curve_q10) >> 14
    } else {
        0
    };

    let mixed = soft_clip(rumble + sub_bass + crack);
    if elapsed < EXPLOSION_ATTACK_SAMPLES {
        ((mixed as i64 * (elapsed + 1) as i64) / EXPLOSION_ATTACK_SAMPLES as i64) as i32
    } else {
        mixed
    }
}

/// Synthesizes one 48 kHz sample of the dramatic `Hurry Up` sudden-death alarm fanfare:
/// 1. Brassy low-pass-warmed 25% pulse lead climbing a 7-note minor/diminished motif into a
///    vibrating climax sustain (`294 Hz -> 831 Hz` over `1.35 s`)
/// 2. Pounding sine sub-bass pulse (`73 Hz -> 175 Hz`) reinforcing every rhythmic hit
fn step_hurry_up(
    elapsed: u32,
    total_samples: u32,
    lead_phase: &mut u32,
    bass_phase: &mut u32,
    lfo_phase: &mut u32,
    lead_lp: &mut i32,
) -> i32 {
    let raw_step = (elapsed / HURRY_UP_STEP_SAMPLES) as usize;
    let is_climax = raw_step >= HURRY_UP_NOTES.len() - 1;
    let step_idx = if is_climax {
        HURRY_UP_NOTES.len() - 1
    } else {
        raw_step
    };
    let step_start = (step_idx as u32) * HURRY_UP_STEP_SAMPLES;
    let in_step = elapsed - step_start;
    let step_len = if is_climax {
        total_samples.saturating_sub(step_start).max(1)
    } else {
        HURRY_UP_STEP_SAMPLES
    };

    let (base_lead_hz, bass_hz) = HURRY_UP_NOTES[step_idx];

    // Add 12 Hz dramatic tension vibrato (±18 Hz) on the held climax note.
    let lead_hz = if is_climax {
        let lfo_step = (((12u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32;
        *lfo_phase = lfo_phase.wrapping_add(lfo_step);
        let lfo_sin = i32::from(SINE_64[((*lfo_phase >> 18) & 63) as usize]);
        let vib = (lfo_sin * 18) >> 15;
        (base_lead_hz as i32 + vib).max(100) as u32
    } else {
        base_lead_hz
    };

    // Per-step envelope in Q10 (`[0, 1024]`): click-free attack + crisp staccato / smooth climax release.
    let env_q10: i32 = if in_step < ATTACK_SAMPLES {
        (((in_step + 1) as u64 * 1024) / ATTACK_SAMPLES as u64) as i32
    } else if is_climax {
        let rem = step_len.saturating_sub(in_step);
        let rem_q10 = ((rem as u64 * 1024) / step_len as u64) as i32;
        (rem_q10 * rem_q10) >> 10
    } else {
        let release_start = (step_len * 17) / 20;
        if in_step < release_start {
            1024 - (((in_step as u64) * 256) / release_start as u64) as i32
        } else {
            let rel_len = step_len.saturating_sub(release_start).max(1);
            let rem = step_len.saturating_sub(in_step);
            ((rem as u64 * 768) / rel_len as u64) as i32
        }
    };

    // 1. Zero-DC 25% duty pulse lead (+3 / -1) smoothed by a warm 1-pole low-pass filter.
    let lead_step = (((lead_hz as u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32;
    *lead_phase = lead_phase.wrapping_add(lead_step);
    let raw_pulse = if (*lead_phase >> 22) == 0 {
        4_800
    } else {
        -1_600
    };
    *lead_lp += ((raw_pulse - *lead_lp) * 760) >> 12;
    let lead = (*lead_lp * env_q10) >> 10;

    // 2. Pounding sine sub-bass pulse matching each dramatic step.
    let bass_step = (((bass_hz as u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32;
    *bass_phase = bass_phase.wrapping_add(bass_step);
    let bass_sine = i32::from(SINE_64[((*bass_phase >> 18) & 63) as usize]);
    let bass_peak = if is_climax { 3_600 } else { 4_400 };
    let bass = (((bass_sine * bass_peak) >> 15) * env_q10) >> 10;

    soft_clip(lead + bass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn higher_priority_supersedes_and_lower_priority_does_not_overlap() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();
        let mut buf = [[0i16; 2]; 256];
        synth.mix_stereo_i16(&mut buf);
        assert!(matches!(synth.voice, SfxVoice::Explosion { .. }));

        // Lower-priority bomb place must not interrupt or layer over an active explosion.
        synth.play_bomb_place();
        assert!(matches!(synth.voice, SfxVoice::Explosion { .. }));

        // Higher-priority player KO cleanly supersedes explosion without layering.
        synth.play_player_ko();
        assert!(matches!(
            synth.voice,
            SfxVoice::Tone {
                kind: SfxKind::PlayerKo,
                elapsed: 0,
                ..
            }
        ));

        // Victory supersedes PlayerKo and cannot be interrupted by Explosion or BombPlace.
        synth.play_victory();
        synth.play_explosion();
        synth.play_bomb_place();
        assert!(matches!(
            synth.voice,
            SfxVoice::Tone {
                kind: SfxKind::Victory,
                ..
            }
        ));
    }

    #[test]
    fn rapid_same_priority_triggers_respect_retrigger_cooldown() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();
        let mut buf = [[0i16; 2]; 1024];
        synth.mix_stereo_i16(&mut buf);
        let elapsed_before = match synth.voice {
            SfxVoice::Explosion { elapsed, .. } => elapsed,
            _ => panic!("expected active explosion"),
        };
        assert_eq!(elapsed_before, 1024);

        // Retriggering within 125 ms (6000 samples) must not hard-restart the explosion.
        synth.play_explosion();
        let elapsed_after = match synth.voice {
            SfxVoice::Explosion { elapsed, .. } => elapsed,
            _ => panic!("expected active explosion"),
        };
        assert_eq!(elapsed_after, 1024);

        // Once past the retrigger window, a new explosion cleanly restarts.
        let mut advance = [[0i16; 2]; 5120];
        synth.mix_stereo_i16(&mut advance);
        synth.play_explosion();
        let elapsed_restarted = match synth.voice {
            SfxVoice::Explosion { elapsed, .. } => elapsed,
            _ => panic!("expected restarted explosion"),
        };
        assert_eq!(elapsed_restarted, 0);
    }

    #[test]
    fn silence_and_mute_clear_active_voice() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_victory();
        synth.silence();
        let mut buf = [[99i16; 2]; 64];
        synth.mix_stereo_i16(&mut buf);
        assert_eq!(buf, [[0, 0]; 64]);

        synth.play_powerup();
        synth.flip_mute();
        synth.flip_mute();
        synth.mix_stereo_i16(&mut buf);
        assert_eq!(buf, [[0, 0]; 64]);
    }

    #[test]
    fn explosion_is_deep_punchy_darkening_rumble_without_high_freq_rattle() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        synth.play_explosion();

        let total = EXPLOSION_TOTAL_SAMPLES as usize;
        let impact_end = (AUDIO_SAMPLE_RATE_HZ as usize * 120) / 1000;
        let mid_end = (AUDIO_SAMPLE_RATE_HZ as usize * 300) / 1000;

        let mut chunk = [[0i16; 2]; 256];
        let mut idx = 0usize;
        let mut first_abs = 0u16;
        let mut peak = 0u16;
        let mut tail_silent = true;

        let mut impact_sq = 0u64;
        let mut mid_sq = 0u64;
        let mut tail_sq = 0u64;
        let mut early_crossings = 0u64;
        let mut tail_crossings = 0u64;
        let mut prev_sample = 0i16;

        while idx < total + 256 {
            synth.mix_stereo_i16(&mut chunk);
            for &[s, _] in &chunk {
                if idx == 0 {
                    first_abs = s.unsigned_abs();
                }
                if idx < total {
                    let abs = s.unsigned_abs();
                    if abs > peak {
                        peak = abs;
                    }
                    let sq = (i64::from(s) * i64::from(s)) as u64;
                    let crossed = idx > 0 && ((prev_sample >= 0) != (s >= 0));
                    if idx < impact_end {
                        impact_sq += sq;
                        if crossed {
                            early_crossings += 1;
                        }
                    } else if idx < mid_end {
                        mid_sq += sq;
                    } else {
                        tail_sq += sq;
                        if crossed {
                            tail_crossings += 1;
                        }
                    }
                } else if s != 0 {
                    tail_silent = false;
                }
                prev_sample = s;
                idx += 1;
            }
        }

        // Click-free soft attack on sample 0, bounded peak, and clean silence after completion.
        assert!(first_abs < 600, "initial sample too loud: {first_abs}");
        assert!(peak >= 6_000, "explosion peak too quiet: {peak}");
        assert!(
            peak <= 16_000,
            "explosion peak exceeded soft ceiling: {peak}"
        );
        assert!(tail_silent, "explosion did not reach clean silence");

        // Mean squared energy must decay smoothly from impact -> mid -> tail.
        let e_impact = impact_sq / impact_end as u64;
        let e_mid = mid_sq / (mid_end - impact_end) as u64;
        let e_tail = tail_sq / (total - mid_end) as u64;
        assert!(
            e_impact > e_mid && e_mid > e_tail && e_tail > 0,
            "expected smooth impact -> mid -> tail decay: {e_impact}, {e_mid}, {e_tail}"
        );

        // Zero-crossing rate proxy: unfiltered 12 kHz LFSR noise has ~6000 Hz ZCR; our low-passed
        // explosion must stay deep and darken further into the rumble tail.
        let early_zcr =
            ((early_crossings * AUDIO_SAMPLE_RATE_HZ as u64) / (2 * impact_end as u64)) as u32;
        let tail_zcr = ((tail_crossings * AUDIO_SAMPLE_RATE_HZ as u64)
            / (2 * (total - mid_end) as u64)) as u32;
        assert!(
            early_zcr < 1_000,
            "early explosion too bright/tinny: {early_zcr} Hz"
        );
        assert!(
            tail_zcr < early_zcr && tail_zcr < 400,
            "explosion tail should darken into deep rumble: early={early_zcr} Hz, tail={tail_zcr} Hz"
        );
    }

    #[test]
    fn hurry_up_is_dramatic_multi_step_rising_tension_fanfare() {
        let mut synth = BomberBadgerSynth::new(SoundToggle::Enabled);
        // Must supersede an active explosion so sudden-death alarm is clearly heard.
        synth.play_explosion();
        synth.play_hurry_up();
        assert!(matches!(synth.voice, SfxVoice::HurryUp { .. }));

        // Lower-priority bomb place must not interrupt the dramatic Hurry Up fanfare.
        synth.play_bomb_place();
        assert!(matches!(synth.voice, SfxVoice::HurryUp { .. }));

        let total = HURRY_UP_TOTAL_SAMPLES as usize;
        let first_step = HURRY_UP_STEP_SAMPLES as usize;
        let climax_start = (HURRY_UP_NOTES.len() - 1) * first_step;
        let climax_end = climax_start + first_step;

        let mut chunk = [[0i16; 2]; 256];
        let mut idx = 0usize;
        let mut first_abs = 0u16;
        let mut peak = 0u16;
        let mut tail_silent = true;
        let mut early_crossings = 0u64;
        let mut climax_crossings = 0u64;
        let mut prev_sample = 0i16;

        while idx < total + 256 {
            synth.mix_stereo_i16(&mut chunk);
            for &[s, _] in &chunk {
                if idx == 0 {
                    first_abs = s.unsigned_abs();
                }
                if idx < total {
                    peak = peak.max(s.unsigned_abs());
                    let crossed = idx > 0 && ((prev_sample >= 0) != (s >= 0));
                    if idx < first_step && crossed {
                        early_crossings += 1;
                    } else if idx >= climax_start && idx < climax_end && crossed {
                        climax_crossings += 1;
                    }
                } else if s != 0 {
                    tail_silent = false;
                }
                prev_sample = s;
                idx += 1;
            }
        }

        assert!(first_abs < 500, "initial sample too loud: {first_abs}");
        assert!(peak >= 4_000, "hurry up peak too quiet: {peak}");
        assert!(peak <= 16_000, "hurry up peak exceeded ceiling: {peak}");
        assert!(tail_silent, "hurry up fanfare did not end in clean silence");
        assert!(
            climax_crossings > early_crossings,
            "hurry up pitch must climb dramatically into climax: early={early_crossings}, climax={climax_crossings}"
        );
    }
}
