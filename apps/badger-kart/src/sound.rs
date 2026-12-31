//! Pure integer 48 kHz stereo retro racing synthesizer (`#![no_std]`, zero-float, zero-heap)
//! implementing [`badger_abi::AudioSource`] for Badger Kart.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// Sound mute toggle state (zero naked booleans).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    On,
    Muted,
}

impl SoundToggle {
    #[must_use]
    pub const fn toggled(self) -> Self {
        match self {
            Self::On => Self::Muted,
            Self::Muted => Self::On,
        }
    }

    #[must_use]
    pub const fn is_on(self) -> bool {
        matches!(self, Self::On)
    }
}

/// Discrete racing sound effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KartSfx {
    CountdownBeep,
    CountdownGo,
    Hop,
    Boost,
    Bump,
    ItemPickup,
    ItemFire,
    Spinout,
    StarPower,
    Lightning,
    FeatherJump,
    GhostSteal,
    LapFanfare,
    FinishFanfare,
}

const MELODY_HZ: [u32; 16] = [
    523, 659, 784, 659, 880, 784, 659, 587, 523, 587, 659, 784, 659, 587, 523, 0,
];
const BASS_HZ: [u32; 16] = [
    131, 131, 196, 196, 175, 175, 196, 196, 131, 131, 165, 165, 147, 147, 196, 196,
];

#[derive(Clone, Copy, Debug)]
struct EngineVoice {
    hz: u32,
    phase: u32,
    active: bool,
    drifting: bool,
    lfsr: u16,
}

impl EngineVoice {
    const fn new() -> Self {
        Self {
            hz: 70,
            phase: 0,
            active: false,
            drifting: false,
            lfsr: 0xACE1,
        }
    }

    fn update(&mut self, speed_q8: i32, drifting: bool, active: bool) {
        self.active = active;
        self.drifting = drifting;
        let abs_spd = speed_q8.unsigned_abs().min(1200);
        self.hz = 62 + (abs_spd * 138) / 1200;
    }

    fn next_sample(&mut self) -> i32 {
        if !self.active {
            return 0;
        }
        let inc = ((self.hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
        self.phase = self.phase.wrapping_add(inc as u32);
        let mut out = if (self.phase >> 29) < 2 { 1_250 } else { -950 };
        if self.drifting {
            let bit = (self.lfsr ^ (self.lfsr >> 2) ^ (self.lfsr >> 3)) & 1;
            self.lfsr = (self.lfsr >> 1) | (bit << 15);
            out += if (self.lfsr & 1) == 0 { 700 } else { -700 };
        }
        out
    }
}

#[derive(Clone, Copy, Debug)]
struct MusicVoice {
    melody_phase: u32,
    bass_phase: u32,
    step_samples: u32,
    step_idx: usize,
    active: bool,
}

impl MusicVoice {
    const fn new() -> Self {
        Self {
            melody_phase: 0,
            bass_phase: 0,
            step_samples: 0,
            step_idx: 0,
            active: false,
        }
    }

    fn next_sample(&mut self) -> i32 {
        if !self.active {
            return 0;
        }
        let step_len = AUDIO_SAMPLE_RATE_HZ / 7;
        self.step_samples += 1;
        if self.step_samples >= step_len {
            self.step_samples = 0;
            self.step_idx = (self.step_idx + 1) % MELODY_HZ.len();
        }
        let mut out = 0i32;
        let m_hz = MELODY_HZ[self.step_idx];
        if m_hz > 0 {
            let inc = ((m_hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
            self.melody_phase = self.melody_phase.wrapping_add(inc as u32);
            out += if (self.melody_phase >> 31) == 0 {
                1_500
            } else {
                -1_500
            };
        }
        let b_hz = BASS_HZ[self.step_idx];
        if b_hz > 0 {
            let inc = ((b_hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
            self.bass_phase = self.bass_phase.wrapping_add(inc as u32);
            out += if (self.bass_phase >> 31) == 0 {
                1_200
            } else {
                -1_200
            };
        }
        out
    }
}

#[derive(Clone, Copy, Debug)]
struct SfxVoice {
    phase: u32,
    hz: u32,
    sweep: i32,
    samples_left: u32,
}

impl SfxVoice {
    const fn new() -> Self {
        Self {
            phase: 0,
            hz: 0,
            sweep: 0,
            samples_left: 0,
        }
    }

    fn trigger(&mut self, hz: u32, sweep: i32, samples: u32) {
        self.hz = hz;
        self.sweep = sweep;
        self.samples_left = samples;
    }

    fn next_sample(&mut self) -> i32 {
        if self.samples_left == 0 {
            return 0;
        }
        self.samples_left -= 1;
        if (self.samples_left & 63) == 0 {
            self.hz = (self.hz as i32 + self.sweep).clamp(110, 2_400) as u32;
        }
        let inc = ((self.hz as u64) << 32) / u64::from(AUDIO_SAMPLE_RATE_HZ);
        self.phase = self.phase.wrapping_add(inc as u32);
        if (self.phase >> 31) == 0 {
            2_900
        } else {
            -2_900
        }
    }
}

/// Zero-heap 48 kHz racing synthesizer composed of 3 independent voices.
#[derive(Clone, Copy, Debug)]
pub struct BadgerKartSynth {
    toggle: SoundToggle,
    engine: EngineVoice,
    music: MusicVoice,
    sfx: SfxVoice,
}

impl Default for BadgerKartSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgerKartSynth {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::On,
            engine: EngineVoice::new(),
            music: MusicVoice::new(),
            sfx: SfxVoice::new(),
        }
    }

    #[must_use]
    pub const fn toggle_state(&self) -> SoundToggle {
        self.toggle
    }

    pub fn toggle_mute(&mut self) {
        self.toggle = self.toggle.toggled();
    }

    /// Updates continuous engine pitch and racing BGM state.
    pub fn update_engine(&mut self, speed_q8: i32, drifting: bool, racing: bool) {
        self.engine.update(speed_q8, drifting, racing);
        self.music.active = racing;
    }

    /// Triggers a one-shot racing SFX.
    pub fn play(&mut self, sfx: KartSfx) {
        let sr = AUDIO_SAMPLE_RATE_HZ;
        match sfx {
            KartSfx::CountdownBeep => self.sfx.trigger(440, 0, sr / 7),
            KartSfx::CountdownGo => self.sfx.trigger(880, 1, sr / 3),
            KartSfx::Hop => self.sfx.trigger(280, 3, sr / 14),
            KartSfx::Boost => self.sfx.trigger(320, 4, sr / 4),
            KartSfx::Bump => self.sfx.trigger(150, -6, sr / 18),
            KartSfx::ItemPickup => self.sfx.trigger(660, 5, sr / 8),
            KartSfx::ItemFire => self.sfx.trigger(520, -4, sr / 9),
            KartSfx::Spinout => self.sfx.trigger(480, -3, sr / 3),
            KartSfx::StarPower => self.sfx.trigger(523, 7, sr / 3),
            KartSfx::Lightning => self.sfx.trigger(1_320, -14, sr / 2),
            KartSfx::FeatherJump => self.sfx.trigger(360, 9, sr / 7),
            KartSfx::GhostSteal => self.sfx.trigger(740, -5, sr / 4),
            KartSfx::LapFanfare => self.sfx.trigger(587, 3, sr / 3),
            KartSfx::FinishFanfare => self.sfx.trigger(784, 2, sr / 2),
        }
    }
}

impl AudioSource for BadgerKartSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if !self.toggle.is_on() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            let mix = self.engine.next_sample() + self.music.next_sample() + self.sfx.next_sample();
            let clamped = mix.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            *frame = [clamped, clamped];
        }
    }
}
