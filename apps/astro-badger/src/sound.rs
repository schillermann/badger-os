//! Original 3-voice integer chiptune synthesizer for Astro Badger
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM):
//! - Voice 1: Pulsing deep-space heartbeat bassline whose cadence tightens across waves.
//! - Voice 2: Dedicated arcade SFX voice (laser fire, asteroid explosion, ship hit, hyperspace,
//!   UFO warble, wave clear fanfare, game over).
//! - Voice 3: Filtered LFSR thruster engine rumble while any ship fires its thrusters.

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample crisp 25%-duty arcade pulse waveform.
const WAVE_PULSE: [i8; 32] = [
    96, 110, 116, 116, 110, 102, 92, 80, -34, -64, -76, -80, -80, -76, -72, -68, -64, -60, -56,
    -52, -48, -46, -44, -42, -40, -38, -36, -34, -32, -28, -22, -16,
];

/// 32-sample warm triangle bass waveform for the space heartbeat.
const WAVE_BASS: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 124, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -124, -112, -96, -80, -64, -48, -32, -16,
];

/// Alternating low heartbeat bass frequencies (Hz) reminiscent of classic vector space shooters.
const HEARTBEAT_NOTES: [u16; 4] = [73, 65, 73, 55];

/// Base interval between heartbeat pulses in samples at Wave 1 (~460 ms).
const BASE_BEAT_SAMPLES: u32 = 22_080;
/// Active tone duration of each heartbeat pulse (~105 ms).
const BEAT_GATE_SAMPLES: u32 = 5_040;

/// Typed local audio mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio output enabled.
    Enabled,
    /// Audio output silenced.
    Muted,
}

impl SoundToggle {
    /// Returns the toggled mute state.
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

/// Typed background heartbeat state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeartbeatState {
    Playing,
    Paused,
}

/// One-shot sound effects emitted by [`crate::AstroBadgerSession`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    /// Crisp descending laser bolt pew.
    Laser,
    /// Asteroid fracture / explosion burst.
    AsteroidExplode,
    /// Player ship destruction crunch.
    ShipHit,
    /// Hyperspace jump warble.
    Hyperspace,
    /// UFO saucer arrival warble.
    UfoAlert,
    /// Ascending wave-clear fanfare.
    WaveClear,
    /// Descending game-over sweep.
    GameOver,
}

impl SoundEffect {
    const fn duration_samples(self) -> u32 {
        match self {
            Self::Laser => 4_800,
            Self::AsteroidExplode => 11_520,
            Self::ShipHit => 24_000,
            Self::Hyperspace => 9_600,
            Self::UfoAlert => 14_400,
            Self::WaveClear => 21_600,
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
}

/// 3-voice pure integer chiptune synthesizer implementing [`AudioSource`].
#[derive(Clone, Copy, Debug)]
pub struct AstroBadgerSynth {
    toggle: SoundToggle,
    heartbeat: HeartbeatState,
    tempo_tier: u8,
    beat_step: u8,
    beat_rem: u32,
    bass_phase: u32,
    sfx_phase: u32,
    sfx: Option<PlayingSfx>,
    thrusting: bool,
    lfsr: u16,
    noise_hold: i16,
    noise_div: u8,
}

impl AstroBadgerSynth {
    /// Code-free primary constructor for an enabled synthesizer ready for live gameplay.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            heartbeat: HeartbeatState::Playing,
            tempo_tier: 1,
            beat_step: 0,
            beat_rem: BASE_BEAT_SAMPLES,
            bass_phase: 0,
            sfx_phase: 0,
            sfx: None,
            thrusting: false,
            lfsr: 0xACE1,
            noise_hold: 0,
            noise_div: 0,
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

    /// Pauses the background heartbeat and thruster rumble (e.g. during pause or game over).
    pub fn pause_bgm(&mut self) {
        self.heartbeat = HeartbeatState::Paused;
        self.thrusting = false;
    }

    /// Resumes the background heartbeat during active gameplay.
    pub fn resume_bgm(&mut self) {
        self.heartbeat = HeartbeatState::Playing;
    }

    /// Updates heartbeat tempo tier (`1..=12`, driven by wave number).
    pub fn set_tempo_tier(&mut self, tier: u8) {
        self.tempo_tier = if tier == 0 { 1 } else { tier.min(12) };
    }

    /// Enables or disables the continuous thruster engine rumble voice.
    pub fn set_thrusting(&mut self, active: bool) {
        self.thrusting = active && self.heartbeat == HeartbeatState::Playing;
    }

    /// Triggers a one-shot arcade sound effect on the SFX voice.
    pub fn play(&mut self, effect: SoundEffect) {
        self.sfx_phase = 0;
        self.sfx = Some(PlayingSfx::start(effect));
    }

    const fn beat_interval_samples(&self) -> u32 {
        let reduction = (self.tempo_tier.saturating_sub(1) as u32).saturating_mul(1_100);
        let raw = BASE_BEAT_SAMPLES.saturating_sub(reduction);
        if raw < 9_600 {
            9_600
        } else {
            raw
        }
    }

    fn next_noise(&mut self, divider: u8) -> i16 {
        self.noise_div = self.noise_div.wrapping_add(1);
        if self.noise_div >= divider {
            self.noise_div = 0;
            let bit = ((self.lfsr) ^ (self.lfsr >> 2) ^ (self.lfsr >> 3) ^ (self.lfsr >> 5)) & 1;
            self.lfsr = (self.lfsr >> 1) | (bit << 15);
            if self.lfsr == 0 {
                self.lfsr = 0xACE1;
            }
            self.noise_hold = if (self.lfsr & 1) != 0 { 96 } else { -96 };
        }
        self.noise_hold
    }

    fn next_sample(&mut self) -> i16 {
        let mut mix: i32 = 0;

        // Voice 1: pulsing deep-space heartbeat bassline.
        if self.heartbeat == HeartbeatState::Playing {
            let interval = self.beat_interval_samples();
            if self.beat_rem == 0 {
                self.beat_step = (self.beat_step + 1) & 3;
                self.beat_rem = interval;
            }
            self.beat_rem -= 1;

            let elapsed_in_beat = interval.saturating_sub(self.beat_rem);
            if elapsed_in_beat < BEAT_GATE_SAMPLES {
                let hz = HEARTBEAT_NOTES[self.beat_step as usize];
                self.bass_phase = self.bass_phase.wrapping_add(freq_to_inc(hz));
                let env = ((BEAT_GATE_SAMPLES - elapsed_in_beat) * 28) / BEAT_GATE_SAMPLES;
                let wave = i32::from(WAVE_BASS[(self.bass_phase >> 27) as usize]);
                mix += wave * (env as i32);
            }
        }

        // Voice 2: one-shot arcade SFX.
        mix += self.sample_sfx();

        // Voice 3: low-frequency filtered thruster rumble.
        if self.thrusting {
            let n = i32::from(self.next_noise(18));
            mix += n * 16;
        }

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

        let elapsed = playing.total - playing.remaining;
        let rem = playing.remaining;
        let total = playing.total;
        playing.remaining -= 1;
        self.sfx = Some(playing);

        match playing.effect {
            SoundEffect::Laser => {
                let hz = 240 + ((rem * 920) / total) as u16;
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_PULSE[(self.sfx_phase >> 27) as usize]);
                let gain = ((rem * 36) / total) as i32;
                wave * gain
            }
            SoundEffect::AsteroidExplode => {
                let n = i32::from(self.next_noise(10));
                let hz = 55 + ((rem * 95) / total) as u16;
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let tone = i32::from(WAVE_BASS[(self.sfx_phase >> 27) as usize]);
                let gain = ((rem * 38) / total) as i32;
                ((n + tone) / 2) * gain
            }
            SoundEffect::ShipHit => {
                let n = i32::from(self.next_noise(14));
                let hz = 42 + ((rem * 160) / total) as u16;
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let tone = i32::from(WAVE_PULSE[(self.sfx_phase >> 27) as usize]);
                let gain = ((rem * 46) / total) as i32;
                ((n + tone) / 2) * gain
            }
            SoundEffect::Hyperspace => {
                let mod_up = ((elapsed / 480) & 1) == 0;
                let hz = if mod_up { 760 } else { 420 };
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_PULSE[(self.sfx_phase >> 27) as usize]);
                let gain = ((rem * 30) / total) as i32;
                wave * gain
            }
            SoundEffect::UfoAlert => {
                let phase_step = (elapsed / 960) & 3;
                let hz = match phase_step {
                    0 => 520,
                    1 => 680,
                    2 => 580,
                    _ => 460,
                };
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_BASS[(self.sfx_phase >> 27) as usize]);
                wave * 26
            }
            SoundEffect::WaveClear => {
                let stage = ((elapsed * 4) / total) as usize;
                let notes: [u16; 4] = [330, 440, 554, 659];
                let hz = notes[if stage < 4 { stage } else { 3 }];
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_PULSE[(self.sfx_phase >> 27) as usize]);
                wave * 38
            }
            SoundEffect::GameOver => {
                let hz = 90 + ((rem * 310) / total) as u16;
                self.sfx_phase = self.sfx_phase.wrapping_add(freq_to_inc(hz));
                let wave = i32::from(WAVE_PULSE[(self.sfx_phase >> 27) as usize]);
                let gain = ((rem * 42) / total) as i32;
                wave * gain
            }
        }
    }
}

impl Default for AstroBadgerSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for AstroBadgerSynth {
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
