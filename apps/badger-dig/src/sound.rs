//! Original 3-voice integer chiptune synthesizer for Badger Dig
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample crisp 25%-duty subterranean adventure pulse lead waveform.
const WAVE_PULSE: [i8; 32] = [
    92, 108, 114, 114, 108, 100, 90, 78, -32, -62, -74, -80, -80, -78, -74, -70, -66, -62, -58,
    -54, -50, -48, -46, -44, -42, -40, -38, -36, -34, -30, -24, -14,
];

/// 32-sample warm triangle bass waveform.
const WAVE_BASS: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 124, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -124, -112, -96, -80, -64, -48, -32, -16,
];

// Note frequencies (Hz) for Badger Dig's playful subterranean D-minor adventure theme.
const A2: u16 = 110;
const AS2: u16 = 117;
const C3: u16 = 131;
const D3: u16 = 147;
const E3: u16 = 165;
const F3: u16 = 175;
const G3: u16 = 196;
const A3: u16 = 220;
const D4: u16 = 294;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const A4: u16 = 440;
const AS4: u16 = 466;
const C5: u16 = 523;
const D5: u16 = 587;
const F5: u16 = 698;

/// Original 32-step subterranean adventure chiptune loop `(lead_hz, bass_hz)`.
const BGM_LOOP: [(u16, u16); 32] = [
    // Bar 1: D minor bouncy cavern riff
    (D4, D3),
    (F4, D3),
    (A4, A2),
    (F4, D3),
    (G4, D3),
    (0, A2),
    (F4, D3),
    (E4, A2),
    // Bar 2: Bb major subterranean lift
    (D4, AS2),
    (F4, AS2),
    (AS4, F3),
    (A4, AS2),
    (G4, AS2),
    (0, F3),
    (F4, AS2),
    (G4, F3),
    // Bar 3: C major nimble tunnel run
    (G4, C3),
    (C5, C3),
    (D5, G3),
    (C5, C3),
    (A4, C3),
    (0, G3),
    (G4, C3),
    (A4, G3),
    // Bar 4: A7 turnaround back to D minor
    (A4, A2),
    (G4, A2),
    (F4, E3),
    (E4, A3),
    (F4, A2),
    (G4, E3),
    (E4, A2),
    (0, A2),
];

/// Base BGM step duration in samples (~150 ms per 8th note).
const BGM_BASE_STEP_SAMPLES: u32 = 7_200;

/// Typed local sound mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio enabled.
    Enabled,
    /// Audio muted locally.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BgmState {
    Playing,
    Paused,
}

/// Waveform selection for the dedicated SFX voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SfxWave {
    Pulse,
    Bass,
    Noise,
}

/// One-shot sound effects emitted by [`crate::BadgerDigSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    /// Short earthy crunch when digging dirt.
    Dig,
    /// Sparkling ascending chime when collecting a diamond.
    Diamond,
    /// Heavy low thud when a boulder lands or is pushed.
    BoulderThud,
    /// Crunch + rising bonus chime when crushing a cave bug.
    EnemyCrush,
    /// Bright unlock fanfare when enough gems are collected to open the exit.
    ExitOpen,
    /// Celebratory arpeggio when entering the open exit.
    CaveClear,
    /// Descending buzz when losing a life.
    Hurt,
    /// Classic descending minor slide on game over.
    GameOver,
}

impl SoundEffect {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::Dig => 2_160,
            Self::Diamond => 7_200,
            Self::BoulderThud => 3_840,
            Self::EnemyCrush => 12_000,
            Self::ExitOpen => 19_200,
            Self::CaveClear => 24_000,
            Self::Hurt => 14_400,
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

    const fn voice_params(self) -> (u16, SfxWave, i32) {
        let elapsed = self.total - self.remaining;
        match self.effect {
            SoundEffect::Dig => {
                let gain = ((self.remaining * 30) / self.total) as i32;
                (320, SfxWave::Noise, gain)
            }
            SoundEffect::Diamond => {
                let stage = ((elapsed * 3) / self.total) as usize;
                let notes: [u16; 3] = [880, 1_175, 1_568];
                let idx = if stage < 3 { stage } else { 2 };
                (notes[idx], SfxWave::Pulse, 40)
            }
            SoundEffect::BoulderThud => {
                let hz = 65 + ((self.remaining * 95) / self.total) as u16;
                let gain = ((self.remaining * 52) / self.total) as i32;
                (hz, SfxWave::Bass, gain)
            }
            SoundEffect::EnemyCrush => {
                if elapsed < self.total / 3 {
                    (220, SfxWave::Noise, 44)
                } else {
                    let stage =
                        (((elapsed - self.total / 3) * 3) / (self.total - self.total / 3)) as usize;
                    let notes: [u16; 3] = [523, 659, 1_047];
                    let idx = if stage < 3 { stage } else { 2 };
                    (notes[idx], SfxWave::Pulse, 42)
                }
            }
            SoundEffect::ExitOpen => {
                let stage = ((elapsed * 4) / self.total) as usize;
                let notes: [u16; 4] = [D4, F4, A4, D5];
                let idx = if stage < 4 { stage } else { 3 };
                (notes[idx], SfxWave::Pulse, 46)
            }
            SoundEffect::CaveClear => {
                let stage = ((elapsed * 5) / self.total) as usize;
                let notes: [u16; 5] = [D4, F4, A4, D5, F5];
                let idx = if stage < 5 { stage } else { 4 };
                (notes[idx], SfxWave::Pulse, 46)
            }
            SoundEffect::Hurt => {
                let hz = 120 + ((self.remaining * 240) / self.total) as u16;
                let gain = ((self.remaining * 44) / self.total) as i32;
                (hz, SfxWave::Pulse, gain)
            }
            SoundEffect::GameOver => {
                let hz = 98 + ((self.remaining * 320) / self.total) as u16;
                let gain = ((self.remaining * 44) / self.total) as i32;
                (hz, SfxWave::Pulse, gain)
            }
        }
    }
}

/// 3-voice pure integer chiptune synthesizer implementing [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerDigSynth {
    toggle: SoundToggle,
    bgm: BgmState,
    tempo_cave: u8,
    bgm_step: usize,
    bgm_step_rem: u32,
    lead_phase: u32,
    bass_phase: u32,
    sfx_phase: u32,
    noise_lfsr: u16,
    sfx: Option<PlayingSfx>,
}

impl BadgerDigSynth {
    /// Code-free primary constructor for an enabled synthesizer ready for live gameplay.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            bgm: BgmState::Playing,
            tempo_cave: 1,
            bgm_step: 0,
            bgm_step_rem: BGM_BASE_STEP_SAMPLES,
            lead_phase: 0,
            bass_phase: 0,
            sfx_phase: 0,
            noise_lfsr: 0xACE1,
            sfx: None,
        }
    }

    /// Current mute toggle state.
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

    /// Scales background music tempo gently with cave progression (`1..=12`).
    pub fn set_tempo_cave(&mut self, cave: u8) {
        self.tempo_cave = if cave == 0 { 1 } else { cave.min(12) };
    }

    /// Triggers one sound effect on the dedicated SFX voice.
    pub fn play(&mut self, effect: SoundEffect) {
        self.sfx_phase = 0;
        self.sfx = Some(PlayingSfx::start(effect));
    }

    const fn step_duration_samples(&self) -> u32 {
        let bonus = (self.tempo_cave.saturating_sub(1) as u32).saturating_mul(220);
        let raw = BGM_BASE_STEP_SAMPLES.saturating_sub(bonus);
        if raw < 4_600 {
            4_600
        } else {
            raw
        }
    }

    fn next_noise_sample(&mut self) -> i8 {
        let bit = (self.noise_lfsr
            ^ (self.noise_lfsr >> 2)
            ^ (self.noise_lfsr >> 3)
            ^ (self.noise_lfsr >> 5))
            & 1;
        self.noise_lfsr = (self.noise_lfsr >> 1) | (bit << 15);
        if (self.noise_lfsr & 1) == 0 {
            88
        } else {
            -88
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
        let (hz, wave, gain) = playing.voice_params();
        playing.remaining -= 1;
        self.sfx = Some(playing);

        let sample = match wave {
            SfxWave::Pulse => {
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                WAVE_PULSE[(self.sfx_phase >> 27) as usize]
            }
            SfxWave::Bass => {
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                WAVE_BASS[(self.sfx_phase >> 27) as usize]
            }
            SfxWave::Noise => self.next_noise_sample(),
        };
        i32::from(sample) * gain
    }
}

impl Default for BadgerDigSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerDigSynth {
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

#[inline]
const fn freq_to_inc(hz: u16) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}
