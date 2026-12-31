//! Zero-heap, pure `#![no_std]` 16-bit retro SNES-style audio synthesizer for [`crate::BomberBadgerSession`].

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// Soft 2 ms attack ramp (`96` samples at 48 kHz) to prevent DC clicks on voice transitions.
const ATTACK_SAMPLES: u32 = AUDIO_SAMPLE_RATE_HZ / 500;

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
            Self::PlayerKo => 6,
            Self::Victory => 7,
        }
    }

    /// Minimum elapsed samples before an equal-priority effect may retrigger (anti-stutter guard).
    const fn min_retrigger_samples(self) -> u32 {
        match self {
            Self::BombPlace | Self::Kick => AUDIO_SAMPLE_RATE_HZ / 20, // 50 ms
            Self::Spring | Self::Warp | Self::PowerUp | Self::Skull => AUDIO_SAMPLE_RATE_HZ / 16, // ~62 ms
            Self::Explosion | Self::PlayerKo => AUDIO_SAMPLE_RATE_HZ / 8, // 125 ms
            Self::Victory => AUDIO_SAMPLE_RATE_HZ / 2,                    // 500 ms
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
        lfsr: u32,
        low_phase: u32,
    },
}

impl SfxVoice {
    const fn active_state(&self) -> Option<(SfxKind, u32)> {
        match *self {
            Self::Silent => None,
            Self::Tone { kind, elapsed, .. } => Some((kind, elapsed)),
            Self::Explosion { elapsed, .. } => Some((SfxKind::Explosion, elapsed)),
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

    /// Triggers a punchy SNES explosion rumble (LFSR noise + low bass drop).
    pub fn play_explosion(&mut self) {
        if !self.voice.can_accept(SfxKind::Explosion) {
            return;
        }
        let total = AUDIO_SAMPLE_RATE_HZ / 3; // ~330 ms
        self.voice = SfxVoice::Explosion {
            elapsed: 0,
            total_samples: total,
            lfsr: 0xACE1_BEEF,
            low_phase: 0,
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
                lfsr,
                low_phase,
            } => {
                if *total_samples == 0 || *elapsed >= *total_samples {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                // Advance 32-bit Galois LFSR every 4th sample for crunchy 12 kHz retro noise.
                if (*elapsed & 3) == 0 {
                    let lsb = *lfsr & 1;
                    *lfsr >>= 1;
                    if lsb != 0 {
                        *lfsr ^= 0xD000_0001;
                    }
                }
                let noise_sign = if (*lfsr & 1) != 0 { 1 } else { -1 };
                // Add low rumble square wave (~75 Hz).
                let bass_step = (75 * 65536) / AUDIO_SAMPLE_RATE_HZ;
                *low_phase = low_phase.wrapping_add(bass_step);
                let bass_sign = if (*low_phase & 0x8000) != 0 { 1 } else { -1 };
                let env = envelope(*elapsed, *total_samples, 5200);
                *elapsed += 1;
                (noise_sign * env * 2 + bass_sign * env) / 3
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
}
