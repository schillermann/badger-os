//! Original 3-voice integer arcade sports chiptune synthesizer for **Badger Smash**
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample punchy 25%-duty arcade synth lead waveform.
const WAVE_PULSE: [i8; 32] = [
    100, 112, 116, 116, 112, 104, 92, 80, -32, -60, -76, -82, -82, -80, -76, -72, -68, -64, -60,
    -56, -52, -48, -46, -44, -42, -40, -38, -36, -34, -30, -24, -16,
];

/// 32-sample warm triangle bass waveform.
const WAVE_BASS: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 124, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -124, -112, -96, -80, -64, -48, -32, -16,
];

// Upbeat synth-sports frequencies (Hz): driving D-minor -> Bb -> C -> A7 arcade groove.
const A2: u16 = 110;
const BB2: u16 = 117;
const C3: u16 = 131;
const D3: u16 = 147;
const F3: u16 = 175;
const G3: u16 = 196;
const A3: u16 = 220;
const D4: u16 = 294;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const A4: u16 = 440;
const BB4: u16 = 466;
const C5: u16 = 523;
const CS5: u16 = 554;
const D5: u16 = 587;
const F5: u16 = 698;

/// Original 32-step high-energy Badger Smash sports loop `(lead_hz, bass_hz)`.
const BGM_LOOP: [(u16, u16); 32] = [
    // Bar 1: D minor punchy riff
    (D5, D3),
    (0, D3),
    (A4, A2),
    (C5, D3),
    (D5, D3),
    (F5, A3),
    (D5, D3),
    (C5, A2),
    // Bar 2: Bb major lift
    (BB4, BB2),
    (D5, BB2),
    (F5, F3),
    (D5, BB2),
    (BB4, BB2),
    (0, F3),
    (A4, BB2),
    (BB4, F3),
    // Bar 3: C major drive
    (C5, C3),
    (0, C3),
    (G4, G3),
    (C5, C3),
    (D5, C3),
    (C5, G3),
    (A4, C3),
    (G4, G3),
    // Bar 4: A7 turnaround
    (A4, A2),
    (CS5, A2),
    (E4, A3),
    (A4, A2),
    (CS5, A3),
    (D5, A2),
    (CS5, A3),
    (0, A2),
];

/// Base 8th-note step duration in samples (~130 ms at 48 kHz for brisk arcade sports feel).
const BGM_BASE_STEP_SAMPLES: u32 = 6_240;

/// Typed local sound mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio output enabled.
    Enabled,
    /// Audio output muted (produces silent PCM).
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

/// Typed background music playback state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgmState {
    Playing,
    Paused,
}

/// One-shot arcade sound effects emitted by [`crate::BadgerSmashSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    /// Crisp disc deflection off a Badger athlete.
    PaddleHit,
    /// Blazing high-speed curved Power Smash boom.
    PowerSmash,
    /// Neon sideline wall ricochet ping.
    WallBounce,
    /// Quick speed-burst dash whoosh.
    Dash,
    /// 3-point outer goal zone fanfare.
    Goal3Pt,
    /// 5-point center bullseye super fanfare.
    Goal5Pt,
    /// Match victory fanfare.
    MatchWin,
}

impl SoundEffect {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::PaddleHit => 2_400,
            Self::PowerSmash => 9_600,
            Self::WallBounce => 1_920,
            Self::Dash => 3_600,
            Self::Goal3Pt => 16_800,
            Self::Goal5Pt => 24_000,
            Self::MatchWin => 36_000,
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
            SoundEffect::PaddleHit => {
                let hz = 420 + ((self.remaining * 340) / self.total) as u16;
                (hz, true, 36)
            }
            SoundEffect::PowerSmash => {
                let hz = 120 + ((self.remaining * 760) / self.total) as u16;
                let gain = 24 + ((self.remaining * 32) / self.total) as i32;
                (hz, true, gain)
            }
            SoundEffect::WallBounce => {
                let hz = if self.remaining > 960 { 780 } else { 980 };
                (hz, true, 26)
            }
            SoundEffect::Dash => {
                let hz = 240 + ((elapsed * 520) / self.total) as u16;
                (hz, false, 30)
            }
            SoundEffect::Goal3Pt => {
                let stage = ((elapsed * 3) / self.total) as usize;
                let notes: [u16; 3] = [D4, F4, A4];
                let idx = if stage < 3 { stage } else { 2 };
                (notes[idx], true, 42)
            }
            SoundEffect::Goal5Pt => {
                let stage = ((elapsed * 5) / self.total) as usize;
                let notes: [u16; 5] = [D4, F4, A4, D5, F5];
                let idx = if stage < 5 { stage } else { 4 };
                (notes[idx], true, 48)
            }
            SoundEffect::MatchWin => {
                let stage = ((elapsed * 6) / self.total) as usize;
                let notes: [u16; 6] = [D4, F4, A4, C5, D5, F5];
                let idx = if stage < 6 { stage } else { 5 };
                (notes[idx], true, 48)
            }
        }
    }
}

/// 3-voice pure integer arcade sports synthesizer implementing [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerSmashSynth {
    toggle: SoundToggle,
    bgm: BgmState,
    rally_boost: u8,
    bgm_step: usize,
    bgm_step_rem: u32,
    lead_phase: u32,
    bass_phase: u32,
    sfx_phase: u32,
    sfx: Option<PlayingSfx>,
}

impl BadgerSmashSynth {
    /// Code-free primary constructor for an enabled synthesizer ready for live play.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            bgm: BgmState::Playing,
            rally_boost: 0,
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

    /// Pauses background music (e.g., while paused or on match over).
    pub fn pause_bgm(&mut self) {
        self.bgm = BgmState::Paused;
    }

    /// Resumes background music during active gameplay.
    pub fn resume_bgm(&mut self) {
        self.bgm = BgmState::Playing;
    }

    /// Adjusts BGM tempo gently upward during long rallies (`0..=12`).
    pub fn set_rally_boost(&mut self, rally: u16) {
        self.rally_boost = rally.min(12) as u8;
    }

    /// Triggers one arcade sound effect on the dedicated SFX voice.
    pub fn play(&mut self, effect: SoundEffect) {
        self.sfx_phase = 0;
        self.sfx = Some(PlayingSfx::start(effect));
    }

    const fn step_duration_samples(&self) -> u32 {
        let bonus = (self.rally_boost as u32).saturating_mul(130);
        let raw = BGM_BASE_STEP_SAMPLES.saturating_sub(bonus);
        if raw < 4_200 {
            4_200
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
                mix += i32::from(WAVE_PULSE[(self.lead_phase >> 27) as usize]) * 16;
            }
            if bass_hz > 0 {
                self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(bass_hz));
                mix += i32::from(WAVE_BASS[(self.bass_phase >> 27) as usize]) * 18;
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

impl Default for BadgerSmashSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerSmashSynth {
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
