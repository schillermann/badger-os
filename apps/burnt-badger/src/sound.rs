//! Original 3-voice integer kitchen-chaos chiptune synthesizer for **Burnt Badger**
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample bright marimba/square hybrid lead waveform.
const WAVE_LEAD: [i8; 32] = [
    96, 112, 118, 116, 108, 96, 80, 62, -24, -56, -74, -84, -86, -82, -76, -68, -60, -54, -48, -42,
    -38, -34, -30, -26, -24, -22, -20, -18, -16, -14, -10, -4,
];

/// 32-sample warm walking-bass triangle waveform.
const WAVE_BASS: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 124, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -124, -112, -96, -80, -64, -48, -32, -16,
];

// Upbeat C-major / F-major / G7 jaunty bistro groove frequencies (Hz).
const C3: u16 = 131;
const D3: u16 = 147;
const E3: u16 = 165;
const F3: u16 = 175;
const G3: u16 = 196;
const A3: u16 = 220;
const B3: u16 = 247;
const C4: u16 = 262;
const G4: u16 = 392;
const A4: u16 = 440;
const B4: u16 = 494;
const C5: u16 = 523;
const D5: u16 = 587;
const E5: u16 = 659;

/// Original 32-step jaunty kitchen bistro loop `(lead_hz, bass_hz)`.
const BGM_LOOP: [(u16, u16); 32] = [
    // Bar 1: C major bounce
    (E5, C3),
    (0, G3),
    (C5, E3),
    (D5, G3),
    (E5, C3),
    (C5, G3),
    (A4, A3),
    (G4, G3),
    // Bar 2: F major lift
    (A4, F3),
    (C5, C4),
    (D5, A3),
    (C5, C4),
    (A4, F3),
    (0, C4),
    (G4, G3),
    (A4, A3),
    // Bar 3: Dm7 -> G7 swing
    (D5, D3),
    (0, A3),
    (C5, F3),
    (A4, A3),
    (B4, G3),
    (D5, D3),
    (C5, B3),
    (B4, G3),
    // Bar 4: C major turnaround
    (C5, C3),
    (E5, G3),
    (D5, E3),
    (C5, G3),
    (G4, C3),
    (A4, G3),
    (B4, G3),
    (0, G3),
];

/// Base 8th-note step duration in samples (~145 ms at 48 kHz).
const BGM_BASE_STEP_SAMPLES: u32 = 6_960;

/// Typed local sound mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    Enabled,
    Muted,
}

impl SoundToggle {
    /// Flips between `Enabled` and `Muted`.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Enabled => Self::Muted,
            Self::Muted => Self::Enabled,
        }
    }
}

/// One-shot sound effects triggered by kitchen and menu events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KitchenSfx {
    MenuMove,
    MenuConfirm,
    Pickup,
    Chop,
    Dash,
    CookDone,
    ServeSuccess,
    OrderFail,
    FireAlarm,
    Extinguish,
    StarFanfare,
    Curse,
}

/// Zero-heap 3-voice integer synthesizer for **Burnt Badger**.
#[derive(Clone, Copy, Debug)]
pub struct BurntBadgerSynth {
    toggle: SoundToggle,
    bgm_active: bool,
    rush_mode: bool,
    step_idx: usize,
    step_samples_left: u32,
    lead_phase: u32,
    bass_phase: u32,
    sfx_phase: u32,
    sfx_freq_hz: u16,
    sfx_freq_step: i16,
    sfx_samples_left: u32,
    sfx_noise: bool,
    lfsr: u16,
}

impl Default for BurntBadgerSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl BurntBadgerSynth {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            bgm_active: false,
            rush_mode: false,
            step_idx: 0,
            step_samples_left: BGM_BASE_STEP_SAMPLES,
            lead_phase: 0,
            bass_phase: 0,
            sfx_phase: 0,
            sfx_freq_hz: 0,
            sfx_freq_step: 0,
            sfx_samples_left: 0,
            sfx_noise: false,
            lfsr: 0xBEEF,
        }
    }

    /// Current mute toggle state.
    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Toggles local sound output on/off.
    pub fn toggle_sound(&mut self) {
        self.toggle = self.toggle.toggled();
    }

    /// Updates background music playback and final-rush tempo boost.
    pub fn set_bgm(&mut self, active: bool, rush_mode: bool) {
        self.bgm_active = active;
        self.rush_mode = rush_mode;
    }

    /// Triggers one-shot [`KitchenSfx`].
    pub fn play_sfx(&mut self, sfx: KitchenSfx) {
        self.sfx_noise = false;
        match sfx {
            KitchenSfx::MenuMove => {
                self.sfx_freq_hz = 520;
                self.sfx_freq_step = 4;
                self.sfx_samples_left = 1_800;
            }
            KitchenSfx::MenuConfirm => {
                self.sfx_freq_hz = 660;
                self.sfx_freq_step = 10;
                self.sfx_samples_left = 3_600;
            }
            KitchenSfx::Pickup => {
                self.sfx_freq_hz = 440;
                self.sfx_freq_step = 12;
                self.sfx_samples_left = 2_200;
            }
            KitchenSfx::Chop => {
                self.sfx_freq_hz = 280;
                self.sfx_freq_step = -14;
                self.sfx_samples_left = 1_900;
                self.sfx_noise = true;
            }
            KitchenSfx::Dash => {
                self.sfx_freq_hz = 320;
                self.sfx_freq_step = 16;
                self.sfx_samples_left = 2_600;
                self.sfx_noise = true;
            }
            KitchenSfx::Curse => {
                self.sfx_freq_hz = 210;
                self.sfx_freq_step = -10;
                self.sfx_samples_left = 4_800;
                self.sfx_noise = true;
            }
            KitchenSfx::CookDone => {
                self.sfx_freq_hz = 880;
                self.sfx_freq_step = 8;
                self.sfx_samples_left = 5_200;
            }
            KitchenSfx::ServeSuccess => {
                self.sfx_freq_hz = 784;
                self.sfx_freq_step = 14;
                self.sfx_samples_left = 8_400;
            }
            KitchenSfx::OrderFail => {
                self.sfx_freq_hz = 240;
                self.sfx_freq_step = -8;
                self.sfx_samples_left = 9_600;
            }
            KitchenSfx::FireAlarm => {
                self.sfx_freq_hz = 960;
                self.sfx_freq_step = -12;
                self.sfx_samples_left = 6_400;
            }
            KitchenSfx::Extinguish => {
                self.sfx_freq_hz = 420;
                self.sfx_freq_step = -4;
                self.sfx_samples_left = 4_800;
                self.sfx_noise = true;
            }
            KitchenSfx::StarFanfare => {
                self.sfx_freq_hz = 587;
                self.sfx_freq_step = 18;
                self.sfx_samples_left = 12_000;
            }
        }
    }

    #[inline]
    fn phase_inc(freq_hz: u16) -> u32 {
        if freq_hz == 0 {
            return 0;
        }
        (((freq_hz as u64) << 24) / AUDIO_SAMPLE_RATE_HZ as u64) as u32
    }

    #[inline]
    fn next_noise(&mut self) -> i32 {
        let bit = (self.lfsr ^ (self.lfsr >> 2) ^ (self.lfsr >> 3) ^ (self.lfsr >> 5)) & 1;
        self.lfsr = (self.lfsr >> 1) | (bit << 15);
        if (self.lfsr & 1) == 0 {
            84
        } else {
            -84
        }
    }
}

impl AudioSource for BurntBadgerSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle == SoundToggle::Muted {
            out.fill([0, 0]);
            return;
        }

        let step_len = if self.rush_mode {
            (BGM_BASE_STEP_SAMPLES * 3) / 4
        } else {
            BGM_BASE_STEP_SAMPLES
        };

        for frame in out.iter_mut() {
            let mut left = 0i32;
            let mut right = 0i32;

            if self.bgm_active {
                if self.step_samples_left == 0 {
                    self.step_idx = (self.step_idx + 1) % BGM_LOOP.len();
                    self.step_samples_left = step_len;
                }
                self.step_samples_left -= 1;

                let (lead_hz, bass_hz) = BGM_LOOP[self.step_idx];
                if lead_hz > 0 {
                    self.lead_phase = self.lead_phase.wrapping_add(Self::phase_inc(lead_hz));
                    let s = WAVE_LEAD[((self.lead_phase >> 19) & 31) as usize] as i32;
                    // Gentle staccato decay inside each 8th note.
                    let env = if self.step_samples_left > step_len / 5 {
                        22
                    } else {
                        8
                    };
                    left += s * env;
                    right += s * (env - 2);
                }
                if bass_hz > 0 {
                    self.bass_phase = self.bass_phase.wrapping_add(Self::phase_inc(bass_hz));
                    let b = WAVE_BASS[((self.bass_phase >> 19) & 31) as usize] as i32;
                    left += b * 18;
                    right += b * 20;
                }
            }

            if self.sfx_samples_left > 0 {
                self.sfx_samples_left -= 1;
                if (self.sfx_samples_left & 255) == 0 {
                    let next_hz =
                        (self.sfx_freq_hz as i32 + self.sfx_freq_step as i32).clamp(110, 1800);
                    self.sfx_freq_hz = next_hz as u16;
                }
                let sfx_sample = if self.sfx_noise {
                    self.next_noise() * 24
                } else {
                    self.sfx_phase = self
                        .sfx_phase
                        .wrapping_add(Self::phase_inc(self.sfx_freq_hz));
                    WAVE_LEAD[((self.sfx_phase >> 19) & 31) as usize] as i32 * 34
                };
                left += sfx_sample;
                right += sfx_sample;
            }

            frame[0] = left.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
            frame[1] = right.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        }
    }
}
