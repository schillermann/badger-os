//! 48 kHz zero-heap integer stereo temple ambience and adventure SFX synthesizer implementing
//! [`badger_abi::AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-float).

use badger_abi::AudioSource;

/// Audio mute toggle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio enabled.
    Enabled,
    /// Audio muted (synthesizer outputs silence).
    Muted,
}

/// One-shot sound effects triggered by Tomb Badger gameplay events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TombSfx {
    /// Crisp stone footstep tap.
    Footstep,
    /// Upward jump whoosh.
    Jump,
    /// Heavy stone ledge-grab and hoist thud.
    LedgeGrab,
    /// Ancient stone lever clank.
    LeverPull,
    /// Deep stone temple gate grinding open.
    GateOpen,
    /// Shimmering golden relic pickup chime.
    RelicPickup,
    /// Badger relic-spark bolt shot.
    SparkShoot,
    /// Stone guardian hit / shattered.
    GuardianHit,
    /// Player hurt / pit fall thump.
    Hurt,
    /// Chamber completed fanfare.
    ChamberClear,
    /// All health depleted.
    GameOver,
}

#[derive(Clone, Copy, Debug)]
struct SfxVoice {
    kind: u8,
    phase: u32,
    freq_hz: u32,
    remaining_samples: u32,
    total_samples: u32,
    gain: i32,
}

impl SfxVoice {
    const KIND_NONE: u8 = 0;
    const KIND_STEP: u8 = 1;
    const KIND_JUMP: u8 = 2;
    const KIND_GRAB: u8 = 3;
    const KIND_LEVER: u8 = 4;
    const KIND_GATE: u8 = 5;
    const KIND_RELIC: u8 = 6;
    const KIND_SPARK: u8 = 7;
    const KIND_HIT: u8 = 8;
    const KIND_HURT: u8 = 9;
    const KIND_CLEAR: u8 = 10;
    const KIND_GAMEOVER: u8 = 11;

    const fn silent() -> Self {
        Self {
            kind: Self::KIND_NONE,
            phase: 0,
            freq_hz: 220,
            remaining_samples: 0,
            total_samples: 1,
            gain: 0,
        }
    }

    fn trigger(&mut self, sfx: TombSfx) {
        self.phase = 0;
        match sfx {
            TombSfx::Footstep => {
                self.kind = Self::KIND_STEP;
                self.freq_hz = 165;
                self.total_samples = 2_400; // 50 ms
                self.gain = 2_400;
            }
            TombSfx::Jump => {
                self.kind = Self::KIND_JUMP;
                self.freq_hz = 240;
                self.total_samples = 5_600; // 116 ms
                self.gain = 3_600;
            }
            TombSfx::LedgeGrab => {
                self.kind = Self::KIND_GRAB;
                self.freq_hz = 140;
                self.total_samples = 4_800; // 100 ms
                self.gain = 4_200;
            }
            TombSfx::LeverPull => {
                self.kind = Self::KIND_LEVER;
                self.freq_hz = 320;
                self.total_samples = 9_600; // 200 ms
                self.gain = 5_000;
            }
            TombSfx::GateOpen => {
                self.kind = Self::KIND_GATE;
                self.freq_hz = 72;
                self.total_samples = 24_000; // 500 ms rumble
                self.gain = 5_400;
            }
            TombSfx::RelicPickup => {
                self.kind = Self::KIND_RELIC;
                self.freq_hz = 587; // D5 -> A5 -> D6 arpeggio
                self.total_samples = 14_400; // 300 ms
                self.gain = 5_600;
            }
            TombSfx::SparkShoot => {
                self.kind = Self::KIND_SPARK;
                self.freq_hz = 760;
                self.total_samples = 4_800; // 100 ms
                self.gain = 4_000;
            }
            TombSfx::GuardianHit => {
                self.kind = Self::KIND_HIT;
                self.freq_hz = 260;
                self.total_samples = 8_000; // 166 ms
                self.gain = 5_200;
            }
            TombSfx::Hurt => {
                self.kind = Self::KIND_HURT;
                self.freq_hz = 150;
                self.total_samples = 12_000; // 250 ms
                self.gain = 5_800;
            }
            TombSfx::ChamberClear => {
                self.kind = Self::KIND_CLEAR;
                self.freq_hz = 440;
                self.total_samples = 28_800; // 600 ms
                self.gain = 6_000;
            }
            TombSfx::GameOver => {
                self.kind = Self::KIND_GAMEOVER;
                self.freq_hz = 220;
                self.total_samples = 24_000; // 500 ms
                self.gain = 5_400;
            }
        }
        self.remaining_samples = self.total_samples;
    }

    fn next_sample(&mut self, noise_bit: i32) -> i32 {
        if self.remaining_samples == 0 || self.kind == Self::KIND_NONE {
            return 0;
        }
        let elapsed = self.total_samples - self.remaining_samples;
        let env = ((self.remaining_samples as i64 * self.gain as i64)
            / (self.total_samples.max(1) as i64)) as i32;

        let freq = match self.kind {
            Self::KIND_JUMP => self.freq_hz + (elapsed >> 4),
            Self::KIND_SPARK => self.freq_hz.saturating_sub(elapsed >> 3).max(180),
            Self::KIND_HURT | Self::KIND_GAMEOVER => {
                self.freq_hz.saturating_sub(elapsed >> 7).max(65)
            }
            Self::KIND_RELIC => {
                let stage = (elapsed * 3) / self.total_samples.max(1);
                match stage {
                    0 => 587,  // D5
                    1 => 880,  // A5
                    _ => 1175, // D6
                }
            }
            Self::KIND_CLEAR => {
                let stage = (elapsed * 4) / self.total_samples.max(1);
                match stage {
                    0 => 440, // A4
                    1 => 554, // C#5
                    2 => 659, // E5
                    _ => 880, // A5
                }
            }
            Self::KIND_LEVER => {
                if elapsed < self.total_samples / 2 {
                    320
                } else {
                    480
                }
            }
            _ => self.freq_hz,
        };

        // Phase accumulator for 48 kHz sample rate (2^32 / 48000 ≈ 89478).
        self.phase = self.phase.wrapping_add(freq.wrapping_mul(89_478));
        self.remaining_samples -= 1;
        if self.remaining_samples == 0 {
            self.kind = Self::KIND_NONE;
        }

        match self.kind {
            Self::KIND_STEP | Self::KIND_GRAB | Self::KIND_GATE => {
                // Low stone rumble + subtle filtered noise.
                let sq = if (self.phase >> 31) == 0 { 1 } else { -1 };
                ((sq * 2 + noise_bit) * env) / 3
            }
            Self::KIND_RELIC | Self::KIND_CLEAR => {
                // Pure triangle wave for shimmering harp/bell chime.
                let tri_u = (self.phase >> 16) as i32;
                let tri = if tri_u < 32_768 {
                    (tri_u - 16_384) >> 7
                } else {
                    (49_152 - tri_u) >> 7
                };
                (tri * env) >> 7
            }
            _ => {
                let sq = if (self.phase >> 31) == 0 { 1 } else { -1 };
                sq * env
            }
        }
    }
}

/// Zero-heap 48 kHz stereo synthesizer for Tomb Badger.
#[derive(Clone, Copy, Debug)]
pub struct TombBadgerSynth {
    toggle: SoundToggle,
    ambience_active: bool,
    drone_phase: u32,
    chime_phase: u32,
    chime_counter: u32,
    lfsr: u32,
    voices: [SfxVoice; 2],
}

impl TombBadgerSynth {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            ambience_active: true,
            drone_phase: 0,
            chime_phase: 0,
            chime_counter: 0,
            lfsr: 0x5A3C_9E21,
            voices: [SfxVoice::silent(); 2],
        }
    }

    /// Toggles audio mute state.
    pub fn toggle_mute(&mut self) {
        self.toggle = match self.toggle {
            SoundToggle::Enabled => SoundToggle::Muted,
            SoundToggle::Muted => SoundToggle::Enabled,
        };
    }

    /// Enables or pauses background cavern ambience (e.g. during pause/game-over).
    pub fn set_ambience(&mut self, active: bool) {
        self.ambience_active = active;
    }

    /// Triggers a one-shot adventure sound effect.
    pub fn trigger(&mut self, sfx: TombSfx) {
        if self.toggle == SoundToggle::Muted {
            return;
        }
        // Pick an idle voice, or overwrite voice 0 for priority SFX.
        let slot = if self.voices[0].remaining_samples == 0 {
            0
        } else if self.voices[1].remaining_samples == 0 {
            1
        } else {
            0
        };
        self.voices[slot].trigger(sfx);
    }

    #[inline]
    fn next_noise_bit(&mut self) -> i32 {
        let bit = (self.lfsr ^ (self.lfsr >> 2) ^ (self.lfsr >> 3) ^ (self.lfsr >> 5)) & 1;
        self.lfsr = (self.lfsr >> 1) | (bit << 31);
        if bit == 0 {
            -1
        } else {
            1
        }
    }
}

impl Default for TombBadgerSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for TombBadgerSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle == SoundToggle::Muted {
            for frame in out.iter_mut() {
                *frame = [0, 0];
            }
            return;
        }

        // Mysterious D-minor pentatonic temple harp motif (very subtle background ambience).
        const MOTIF_HZ: [u32; 8] = [147, 175, 220, 262, 220, 175, 165, 147];

        for frame in out.iter_mut() {
            let noise = self.next_noise_bit();
            let sfx = self.voices[0].next_sample(noise) + self.voices[1].next_sample(noise);

            let (amb_l, amb_r) = if self.ambience_active {
                // Soft low temple cavern drone (D2 = 73 Hz).
                self.drone_phase = self.drone_phase.wrapping_add(73 * 89_478);
                let tri_u = (self.drone_phase >> 16) as i32;
                let drone = if tri_u < 32_768 {
                    (tri_u - 16_384) >> 9
                } else {
                    (49_152 - tri_u) >> 9
                };

                // Slow echoing temple harp pluck every 0.75 s (36,000 samples).
                self.chime_counter = self.chime_counter.wrapping_add(1);
                let note_idx = ((self.chime_counter / 36_000) as usize) & 7;
                let note_pos = self.chime_counter % 36_000;
                self.chime_phase = self
                    .chime_phase
                    .wrapping_add(MOTIF_HZ[note_idx].wrapping_mul(89_478));
                let c_u = (self.chime_phase >> 16) as i32;
                let c_tri = if c_u < 32_768 {
                    (c_u - 16_384) >> 8
                } else {
                    (49_152 - c_u) >> 8
                };
                let decay = if note_pos < 24_000 {
                    ((24_000 - note_pos) / 48) as i32
                } else {
                    0
                };
                let chime = (c_tri * decay) >> 8;
                (drone * 10 + chime, drone * 10 + ((chime * 3) >> 2))
            } else {
                (0, 0)
            };

            let left = (sfx + amb_l).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            let right = (sfx + amb_r).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            *frame = [left, right];
        }
    }
}
