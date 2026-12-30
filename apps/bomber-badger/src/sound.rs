//! Zero-heap, pure `#![no_std]` 16-bit retro SNES-style audio synthesizer for [`crate::BomberBadgerSession`].

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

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

/// Active one-shot sound effect voice.
#[derive(Clone, Copy, Debug)]
enum SfxVoice {
    Silent,
    Tone {
        freq_hz: u32,
        end_freq_hz: u32,
        samples_left: u32,
        total_samples: u32,
        phase: u32,
    },
    Explosion {
        samples_left: u32,
        total_samples: u32,
        lfsr: u32,
        low_phase: u32,
    },
}

/// 2-voice zero-heap retro synthesizer implementing [`AudioSource`] at 48 kHz.
#[derive(Clone, Copy, Debug)]
pub struct BomberBadgerSynth {
    toggle: SoundToggle,
    tone: SfxVoice,
    noise: SfxVoice,
}

impl BomberBadgerSynth {
    /// Creates a quiet synth with the given `toggle`.
    #[must_use]
    pub const fn new(toggle: SoundToggle) -> Self {
        Self {
            toggle,
            tone: SfxVoice::Silent,
            noise: SfxVoice::Silent,
        }
    }

    /// Current mute preference.
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Flips mute state.
    pub fn flip_mute(&mut self) {
        self.toggle = self.toggle.flipped();
    }

    /// Triggers a short "pop/thump" when placing a bomb.
    pub fn play_bomb_place(&mut self) {
        let total = AUDIO_SAMPLE_RATE_HZ / 14; // ~70 ms
        self.tone = SfxVoice::Tone {
            freq_hz: 320,
            end_freq_hz: 150,
            samples_left: total,
            total_samples: total,
            phase: 0,
        };
    }

    /// Triggers a punchy SNES explosion rumble (LFSR noise + low bass drop).
    pub fn play_explosion(&mut self) {
        let total = AUDIO_SAMPLE_RATE_HZ / 3; // ~330 ms
        self.noise = SfxVoice::Explosion {
            samples_left: total,
            total_samples: total,
            lfsr: 0xACE1_BEEF,
            low_phase: 0,
        };
    }

    /// Triggers a bright rising chime on power-up pickup.
    pub fn play_powerup(&mut self) {
        let total = AUDIO_SAMPLE_RATE_HZ / 6; // ~166 ms
        self.tone = SfxVoice::Tone {
            freq_hz: 520,
            end_freq_hz: 1040,
            samples_left: total,
            total_samples: total,
            phase: 0,
        };
    }

    /// Triggers a descending defeat tone when a player is eliminated.
    pub fn play_player_ko(&mut self) {
        let total = AUDIO_SAMPLE_RATE_HZ / 3; // ~330 ms
        self.tone = SfxVoice::Tone {
            freq_hz: 440,
            end_freq_hz: 110,
            samples_left: total,
            total_samples: total,
            phase: 0,
        };
    }

    /// Triggers a cheerful victory tone when a round finishes.
    pub fn play_victory(&mut self) {
        let total = AUDIO_SAMPLE_RATE_HZ / 2; // 500 ms
        self.tone = SfxVoice::Tone {
            freq_hz: 440,
            end_freq_hz: 880,
            samples_left: total,
            total_samples: total,
            phase: 0,
        };
    }

    fn step_voice(voice: &mut SfxVoice) -> i32 {
        match voice {
            SfxVoice::Silent => 0,
            SfxVoice::Tone {
                freq_hz,
                end_freq_hz,
                samples_left,
                total_samples,
                phase,
            } => {
                if *samples_left == 0 || *total_samples == 0 {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                let elapsed = total_samples.saturating_sub(*samples_left);
                let cur_freq = if *end_freq_hz >= *freq_hz {
                    *freq_hz + ((*end_freq_hz - *freq_hz) * elapsed) / *total_samples
                } else {
                    *freq_hz - ((*freq_hz - *end_freq_hz) * elapsed) / *total_samples
                };
                let step = (cur_freq.max(40) * 65536) / AUDIO_SAMPLE_RATE_HZ;
                *phase = phase.wrapping_add(step);
                let env = ((*samples_left as u64 * 4500) / (*total_samples as u64)) as i32;
                *samples_left -= 1;
                if (*phase & 0x8000) != 0 {
                    env
                } else {
                    -env
                }
            }
            SfxVoice::Explosion {
                samples_left,
                total_samples,
                lfsr,
                low_phase,
            } => {
                if *samples_left == 0 || *total_samples == 0 {
                    *voice = SfxVoice::Silent;
                    return 0;
                }
                // Advance 32-bit Galois LFSR every 4th sample for crunchy 12 kHz retro noise.
                if (*samples_left & 3) == 0 {
                    let lsb = *lfsr & 1;
                    *lfsr >>= 1;
                    if lsb != 0 {
                        *lfsr ^= 0xD000_0001;
                    }
                }
                let noise_sign = if (*lfsr & 1) != 0 { 1 } else { -1 };
                // Add low rumble square wave (~90 Hz -> 45 Hz).
                let bass_step = (75 * 65536) / AUDIO_SAMPLE_RATE_HZ;
                *low_phase = low_phase.wrapping_add(bass_step);
                let bass_sign = if (*low_phase & 0x8000) != 0 { 1 } else { -1 };
                let env = ((*samples_left as u64 * 5200) / (*total_samples as u64)) as i32;
                *samples_left -= 1;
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
            let mixed = (Self::step_voice(&mut self.tone) + Self::step_voice(&mut self.noise))
                .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            *frame = [mixed, mixed];
        }
    }
}
