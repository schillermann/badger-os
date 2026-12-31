//! Original 3-voice integer chiptune synthesizer for Badger Fall
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample crisp 25%-duty arcade pulse lead waveform.
const WAVE_PULSE: [i8; 32] = [
    96, 108, 112, 112, 108, 100, 92, 84, -36, -64, -76, -80, -80, -78, -74, -70, -66, -62, -58,
    -54, -50, -48, -46, -44, -42, -40, -38, -36, -34, -32, -28, -20,
];

/// 32-sample smooth triangle bass waveform.
const WAVE_BASS: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 124, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -124, -112, -96, -80, -64, -48, -32, -16,
];

// Note frequencies (Hz) for Badger Fall's original upbeat arcade theme (A minor -> F -> G -> E).
const E2: u16 = 82;
const F2: u16 = 87;
const G2: u16 = 98;
const A2: u16 = 110;
const B2: u16 = 123;
const C3: u16 = 131;
const D3: u16 = 147;
const E3: u16 = 165;
const C4: u16 = 262;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const GS4: u16 = 415;
const A4: u16 = 440;
const B4: u16 = 494;
const C5: u16 = 523;
const D5: u16 = 587;
const E5: u16 = 659;

/// Original 32-step Badger Fall chiptune background loop `(lead_hz, bass_hz)`.
const BGM_LOOP: [(u16, u16); 32] = [
    // Bar 1: A minor arpeggio
    (A4, A2),
    (C5, A2),
    (E5, E3),
    (C5, A2),
    (A4, A2),
    (0, E3),
    (G4, A2),
    (A4, E3),
    // Bar 2: F major lift
    (F4, F2),
    (A4, F2),
    (C5, C3),
    (A4, F2),
    (F4, F2),
    (0, C3),
    (E4, F2),
    (F4, C3),
    // Bar 3: G major stride
    (G4, G2),
    (B4, G2),
    (D5, D3),
    (B4, G2),
    (G4, G2),
    (0, D3),
    (A4, G2),
    (B4, D3),
    // Bar 4: E dominant turnaround
    (E4, E2),
    (GS4, E2),
    (B4, B2),
    (E5, E3),
    (D5, E2),
    (C5, B2),
    (B4, E2),
    (0, E2),
];

/// Base BGM step duration in samples at Level 1 (~145 ms per 8th note).
const BGM_BASE_STEP_SAMPLES: u32 = 6_960;

/// Typed local sound mute toggle (replaces naked `muted: bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    Enabled,
    Muted,
}

impl SoundToggle {
    /// Returns the toggled state.
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Enabled => Self::Muted,
            Self::Muted => Self::Enabled,
        }
    }

    /// Returns `true` when muted.
    #[must_use]
    pub const fn is_muted(self) -> bool {
        matches!(self, Self::Muted)
    }
}

/// Typed background music playback state (replaces naked `bgm_active: bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgmState {
    Playing,
    Paused,
}

/// One-shot arcade sound effect events emitted by [`crate::BadgerFallSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    Move,
    Rotate,
    SoftDrop,
    HardDrop,
    Lock,
    Hold,
    LineClear(u8),
    LevelUp,
    GameOver,
}

impl SoundEffect {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::Move => 1_200,
            Self::Rotate => 2_160,
            Self::SoftDrop => 960,
            Self::HardDrop => 4_800,
            Self::Lock => 1_920,
            Self::Hold => 3_360,
            Self::LineClear(lines) if lines >= 4 => 21_600,
            Self::LineClear(_) => 12_480,
            Self::LevelUp => 19_200,
            Self::GameOver => 38_400,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PlayingSfx {
    effect: SoundEffect,
    remaining: u32,
    total: u32,
}

impl PlayingSfx {
    const fn start(effect: SoundEffect) -> Self {
        let total = effect.duration_samples();
        Self {
            effect,
            remaining: total,
            total,
        }
    }

    /// Returns `(frequency_hz, use_pulse_wave, gain)` for the current playback position.
    const fn voice_params(self) -> (u16, bool, i32) {
        let elapsed = self.total - self.remaining;
        match self.effect {
            SoundEffect::Move => (540, true, 22),
            SoundEffect::Rotate => (if self.remaining > 1_080 { 660 } else { 880 }, true, 28),
            SoundEffect::SoftDrop => (280, false, 18),
            SoundEffect::HardDrop => (80 + ((self.remaining * 180) / self.total) as u16, false, 46),
            SoundEffect::Lock => (190, false, 30),
            SoundEffect::Hold => (if self.remaining > 1_680 { 440 } else { 587 }, true, 26),
            SoundEffect::LineClear(lines) => {
                let stage = ((elapsed * 4) / self.total) as usize;
                let notes: [u16; 4] = if lines >= 4 {
                    [523, 659, 784, 1_047]
                } else {
                    [440, 523, 659, 784]
                };
                let idx = if stage < 4 { stage } else { 3 };
                (notes[idx], true, 44)
            }
            SoundEffect::LevelUp => {
                let stage = ((elapsed * 4) / self.total) as usize;
                let notes: [u16; 4] = [C4, E4, G4, C5];
                let idx = if stage < 4 { stage } else { 3 };
                (notes[idx], true, 42)
            }
            SoundEffect::GameOver => {
                let hz = 110 + ((self.remaining * 330) / self.total) as u16;
                let gain = ((self.remaining * 42) / self.total) as i32;
                (hz, true, gain)
            }
        }
    }
}

/// 3-voice pure integer chiptune synthesizer implementing [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerFallSynth {
    toggle: SoundToggle,
    bgm: BgmState,
    tempo_level: u8,
    bgm_step: usize,
    bgm_step_rem: u32,
    lead_phase: u32,
    bass_phase: u32,
    sfx_phase: u32,
    sfx: Option<PlayingSfx>,
}

impl BadgerFallSynth {
    /// Code-free primary constructor for an enabled synthesizer ready for live gameplay.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            bgm: BgmState::Playing,
            tempo_level: 1,
            bgm_step: 0,
            bgm_step_rem: BGM_BASE_STEP_SAMPLES,
            lead_phase: 0,
            bass_phase: 0,
            sfx_phase: 0,
            sfx: None,
        }
    }

    /// Current mute state.
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Toggles local audio mute.
    pub fn toggle_mute(&mut self) {
        self.toggle = self.toggle.toggled();
    }

    /// Pauses background music (e.g. during pause or game over).
    pub fn pause_bgm(&mut self) {
        self.bgm = BgmState::Paused;
    }

    /// Resumes background music during active gameplay.
    pub fn resume_bgm(&mut self) {
        self.bgm = BgmState::Playing;
    }

    /// Scales background music tempo gently with the current game level (`1..=20`).
    pub fn set_tempo_level(&mut self, level: u8) {
        self.tempo_level = if level == 0 { 1 } else { level.min(20) };
    }

    /// Triggers one arcade sound effect on the dedicated SFX voice.
    pub fn play(&mut self, effect: SoundEffect) {
        self.sfx_phase = 0;
        self.sfx = Some(PlayingSfx::start(effect));
    }

    const fn step_duration_samples(&self) -> u32 {
        let bonus = (self.tempo_level.saturating_sub(1) as u32).saturating_mul(140);
        let raw = BGM_BASE_STEP_SAMPLES.saturating_sub(bonus);
        if raw < 4_320 {
            4_320
        } else {
            raw
        }
    }

    fn next_sample(&mut self) -> i16 {
        let mut mix: i32 = 0;

        if self.bgm == BgmState::Playing {
            let step_len = self.step_duration_samples();
            if self.bgm_step_rem == 0 {
                self.bgm_step = (self.bgm_step + 1) % BGM_LOOP.len();
                self.bgm_step_rem = step_len;
            }
            self.bgm_step_rem -= 1;

            let (lead_hz, bass_hz) = BGM_LOOP[self.bgm_step];
            if lead_hz > 0 && self.bgm_step_rem > step_len / 5 {
                self.lead_phase = self.lead_phase.wrapping_add(freq_to_inc(lead_hz));
                mix += i32::from(WAVE_PULSE[(self.lead_phase >> 27) as usize]) * 18;
            }
            if bass_hz > 0 {
                self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(bass_hz));
                mix += i32::from(WAVE_BASS[(self.bass_phase >> 27) as usize]) * 20;
            }
        }

        mix += self.sample_sfx();
        mix.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }

    fn sample_sfx(&mut self) -> i32 {
        let Some(mut playing) = self.sfx else {
            return 0;
        };
        if playing.remaining == 0 {
            self.sfx = None;
            return 0;
        }
        let (hz, use_pulse, gain) = playing.voice_params();
        playing.remaining -= 1;
        self.sfx = Some(playing);

        self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
        let idx = (self.sfx_phase >> 27) as usize;
        let sample = if use_pulse {
            WAVE_PULSE[idx]
        } else {
            WAVE_BASS[idx]
        };
        i32::from(sample) * gain
    }
}

impl Default for BadgerFallSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerFallSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle.is_muted() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            let s = self.next_sample();
            *frame = [s, s];
        }
    }
}

/// Converts frequency in Hz into a 32-bit phase accumulator increment at `AUDIO_SAMPLE_RATE_HZ`.
#[inline]
const fn freq_to_inc(hz: u16) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}
