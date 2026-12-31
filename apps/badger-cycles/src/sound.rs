//! Original 3-voice integer synthwave synthesizer for Badger Cycles
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample bright sawtooth waveform for driving synthwave basslines.
const WAVE_SAW: [i8; 32] = [
    -120, -112, -104, -96, -88, -80, -72, -64, -56, -48, -40, -32, -24, -16, -8, 0, 8, 16, 24, 32,
    40, 48, 56, 64, 72, 80, 88, 96, 104, 112, 120, 96,
];

/// 32-sample crisp 25%-duty neon pulse waveform for synthwave arpeggios and SFX.
const WAVE_ARP: [i8; 32] = [
    104, 114, 116, 114, 108, 100, 92, 80, -40, -68, -80, -84, -82, -78, -74, -68, -64, -60, -56,
    -52, -48, -46, -44, -42, -40, -38, -36, -34, -30, -24, -16, -8,
];

// Synthwave note frequencies (Hz): D minor -> Bb major -> C major -> A minor/dominant.
const D2: u16 = 73;
const F2: u16 = 87;
const G2: u16 = 98;
const A2: u16 = 110;
const BB2: u16 = 117;
const C3: u16 = 131;
const D3: u16 = 147;
const D4: u16 = 294;
const E4: u16 = 330;
const F4: u16 = 349;
const G4: u16 = 392;
const A4: u16 = 440;
const BB4: u16 = 466;
const C5: u16 = 523;
const CS5: u16 = 554;
const D5: u16 = 587;
const E5: u16 = 659;
const F5: u16 = 698;

/// 32-step driving 16th-note synthwave background loop `(arp_hz, bass_hz)`.
const BGM_LOOP: [(u16, u16); 32] = [
    // Bar 1: D minor pulse
    (D4, D2),
    (F4, D2),
    (A4, D3),
    (D5, D2),
    (A4, D2),
    (F4, D3),
    (E5, D2),
    (D5, D2),
    // Bar 2: Bb major lift
    (D4, BB2),
    (F4, BB2),
    (BB4, F2),
    (D5, BB2),
    (F5, BB2),
    (D5, F2),
    (BB4, BB2),
    (F4, BB2),
    // Bar 3: C major drive
    (E4, C3),
    (G4, C3),
    (C5, G2),
    (E5, C3),
    (C5, C3),
    (G4, G2),
    (D5, C3),
    (C5, C3),
    // Bar 4: A7 neon tension turnaround
    (E4, A2),
    (A4, A2),
    (CS5, A2),
    (E5, A2),
    (D5, A2),
    (CS5, A2),
    (A4, A2),
    (0, A2),
];

/// 16th-note step duration in samples at 48 kHz (`120 ms` ≈ 125 BPM).
const BGM_STEP_SAMPLES: u32 = 5_760;

/// Typed local sound mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio output enabled.
    Enabled,
    /// Audio output muted (fills output buffer with silence).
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

/// One-shot synthwave sound effects emitted by [`crate::BadgerCyclesSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    /// Crisp steering turn blip.
    Turn,
    /// Short rising turbo boost hum.
    Turbo,
    /// Filtered noise + sub-bass light-cycle derez crash burst.
    Crash,
    /// Ascending synthwave round-victory arpeggio.
    RoundWin,
    /// Triumphant match-champion fanfare.
    Champion,
}

impl SoundEffect {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::Turn => 1_440,
            Self::Turbo => 2_880,
            Self::Crash => 16_800,
            Self::RoundWin => 19_200,
            Self::Champion => 38_400,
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

    /// Returns `(frequency_hz, use_noise, gain)` for the current playback position.
    const fn voice_params(self) -> (u16, bool, i32) {
        let elapsed = self.total - self.remaining;
        match self.effect {
            SoundEffect::Turn => {
                let hz = if self.remaining > 720 { 660 } else { 880 };
                (hz, false, 24)
            }
            SoundEffect::Turbo => {
                let hz = 220 + ((elapsed * 260) / self.total) as u16;
                (hz, false, 28)
            }
            SoundEffect::Crash => {
                let hz = 65 + ((self.remaining * 200) / self.total) as u16;
                let gain = ((self.remaining * 52) / self.total) as i32;
                (hz, true, gain)
            }
            SoundEffect::RoundWin => {
                let stage = ((elapsed * 4) / self.total) as usize;
                let notes: [u16; 4] = [D4, F4, A4, D5];
                let idx = if stage < 4 { stage } else { 3 };
                (notes[idx], false, 40)
            }
            SoundEffect::Champion => {
                let stage = ((elapsed * 6) / self.total) as usize;
                let notes: [u16; 6] = [D4, F4, A4, D5, E5, F5];
                let idx = if stage < 6 { stage } else { 5 };
                (notes[idx], false, 44)
            }
        }
    }
}

/// 3-voice pure integer synthwave synthesizer implementing [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct BadgerCyclesSynth {
    toggle: SoundToggle,
    bgm: BgmState,
    bgm_step: usize,
    bgm_step_rem: u32,
    arp_phase: u32,
    bass_phase: u32,
    sfx_phase: u32,
    lfsr: u16,
    sfx: Option<PlayingSfx>,
}

impl BadgerCyclesSynth {
    /// Code-free primary constructor for an enabled synthesizer ready for live gameplay.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            bgm: BgmState::Playing,
            bgm_step: 0,
            bgm_step_rem: BGM_STEP_SAMPLES,
            arp_phase: 0,
            bass_phase: 0,
            sfx_phase: 0,
            lfsr: 0xACE1,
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

    /// Pauses background music (e.g. during pause or match over).
    pub fn pause_bgm(&mut self) {
        self.bgm = BgmState::Paused;
    }

    /// Resumes background music during active gameplay.
    pub fn resume_bgm(&mut self) {
        self.bgm = BgmState::Playing;
    }

    /// Triggers one synthwave sound effect on the dedicated SFX voice.
    pub fn play(&mut self, effect: SoundEffect) {
        // Avoid cutting off a crash or fanfare with a tiny turn/turbo blip.
        if let Some(current) = self.sfx {
            let current_high = matches!(
                current.effect,
                SoundEffect::Crash | SoundEffect::RoundWin | SoundEffect::Champion
            );
            let next_low = matches!(effect, SoundEffect::Turn | SoundEffect::Turbo);
            if current_high && next_low && current.remaining > 0 {
                return;
            }
        }
        self.sfx_phase = 0;
        self.sfx = Some(PlayingSfx::start(effect));
    }

    fn next_noise(&mut self) -> i8 {
        let bit = self.lfsr & 1;
        self.lfsr >>= 1;
        if bit != 0 {
            self.lfsr ^= 0xB400;
        }
        ((self.lfsr & 0xFF) as i16 - 128) as i8
    }

    fn next_stereo_sample(&mut self) -> [i16; 2] {
        let mut left: i32 = 0;
        let mut right: i32 = 0;

        if self.bgm == BgmState::Playing {
            if self.bgm_step_rem == 0 {
                self.bgm_step = (self.bgm_step + 1) % BGM_LOOP.len();
                self.bgm_step_rem = BGM_STEP_SAMPLES;
            }
            self.bgm_step_rem -= 1;

            let (arp_hz, bass_hz) = BGM_LOOP[self.bgm_step];
            if arp_hz > 0 && self.bgm_step_rem > BGM_STEP_SAMPLES / 4 {
                self.arp_phase = self.arp_phase.wrapping_add(freq_to_inc(arp_hz));
                let arp_raw = i32::from(WAVE_ARP[(self.arp_phase >> 27) as usize]);
                if (self.bgm_step & 1) == 0 {
                    left += arp_raw * 18;
                    right += arp_raw * 13;
                } else {
                    left += arp_raw * 13;
                    right += arp_raw * 18;
                }
            }
            if bass_hz > 0 {
                self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(bass_hz));
                let bass_raw = i32::from(WAVE_SAW[(self.bass_phase >> 27) as usize]) * 19;
                left += bass_raw;
                right += bass_raw;
            }
        }

        let sfx = self.sample_sfx();
        left += sfx;
        right += sfx;

        [
            left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
        ]
    }

    fn sample_sfx(&mut self) -> i32 {
        let Some(mut playing) = self.sfx else {
            return 0;
        };
        if playing.remaining == 0 {
            self.sfx = None;
            return 0;
        }
        let (hz, use_noise, gain) = playing.voice_params();
        playing.remaining -= 1;
        self.sfx = Some(playing);

        self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
        let idx = (self.sfx_phase >> 27) as usize;
        let sample = if use_noise {
            let tone = i32::from(WAVE_SAW[idx]);
            let noise = i32::from(self.next_noise());
            (tone + noise) / 2
        } else {
            i32::from(WAVE_ARP[idx])
        };
        sample * gain
    }
}

impl Default for BadgerCyclesSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerCyclesSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle.is_muted() {
            out.fill([0, 0]);
            return;
        }
        for frame in out.iter_mut() {
            *frame = self.next_stereo_sample();
        }
    }
}

#[inline]
const fn freq_to_inc(hz: u16) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}
