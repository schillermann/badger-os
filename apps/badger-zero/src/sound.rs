//! 48 kHz pure-integer stereo anti-gravity turbine, F-Zero synth soundtrack, and SFX engine
//! (`#![no_std]`, zero-heap, zero-float) implementing [`badger_abi::AudioSource`].

use badger_abi::AudioSource;

const SAMPLE_RATE: u32 = 48_000;

/// Mute state for [`BadgerZeroSynth`].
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

/// One-shot racing & UI sound effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZeroSfx {
    UiMove,
    UiConfirm,
    CountdownBeep,
    CountdownGo,
    Dash,
    Boost,
    Jump,
    PitCharge,
    WallSpark,
    Collision,
    Explode,
    LapChime,
    FinishFanfare,
}

#[derive(Clone, Copy, Debug)]
struct Voice {
    phase: u32,
    freq_hz: u32,
    freq_slide: i32,
    remaining_samples: u32,
    total_samples: u32,
    gain: i32,
    noise: bool,
}

impl Voice {
    const SILENT: Self = Self {
        phase: 0,
        freq_hz: 440,
        freq_slide: 0,
        remaining_samples: 0,
        total_samples: 1,
        gain: 0,
        noise: false,
    };

    fn trigger(&mut self, freq_hz: u32, freq_slide: i32, duration_ms: u32, gain: i32, noise: bool) {
        self.phase = 0;
        self.freq_hz = freq_hz.max(40);
        self.freq_slide = freq_slide;
        let samples = (SAMPLE_RATE * duration_ms) / 1000;
        self.remaining_samples = samples.max(1);
        self.total_samples = samples.max(1);
        self.gain = gain;
        self.noise = noise;
    }

    fn next_sample(&mut self, lfsr: &mut u32) -> i32 {
        if self.remaining_samples == 0 {
            return 0;
        }
        self.remaining_samples -= 1;

        if self.remaining_samples % 256 == 0 && self.freq_slide != 0 {
            let next = (self.freq_hz as i32 + self.freq_slide).clamp(40, 6_000);
            self.freq_hz = next as u32;
        }

        let env =
            ((self.remaining_samples as i64 * self.gain as i64) / self.total_samples as i64) as i32;

        if self.noise {
            *lfsr = lfsr.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = ((*lfsr >> 16) as i16) as i32;
            (n * env) >> 15
        } else {
            let step = ((u64::from(self.freq_hz) << 32) / u64::from(SAMPLE_RATE)) as u32;
            self.phase = self.phase.wrapping_add(step);
            // Saw/pulse blend for crisp futuristic synth timbre.
            if self.phase < 0x8000_0000 {
                env
            } else {
                -env
            }
        }
    }
}

/// High-energy F-Zero-inspired driving bass & lead sequence (Hz).
const BASS_SEQ: [u16; 16] = [
    110, 110, 165, 110, 131, 131, 196, 131, 147, 147, 220, 147, 165, 196, 220, 165,
];
const LEAD_SEQ: [u16; 16] = [
    440, 0, 523, 587, 659, 0, 587, 523, 440, 0, 659, 784, 880, 784, 659, 587,
];

/// Zero-heap 48 kHz integer stereo synthesizer for Badger Zero.
#[derive(Clone, Copy, Debug)]
pub struct BadgerZeroSynth {
    sound: SoundToggle,
    racing_audio: bool,
    turbine_phase: u32,
    turbine_freq_hz: u32,
    turbine_gain: i32,
    music_step: usize,
    music_sample_counter: u32,
    bass_phase: u32,
    lead_phase: u32,
    voices: [Voice; 3],
    next_voice: usize,
    lfsr: u32,
}

impl BadgerZeroSynth {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sound: SoundToggle::On,
            racing_audio: false,
            turbine_phase: 0,
            turbine_freq_hz: 110,
            turbine_gain: 0,
            music_step: 0,
            music_sample_counter: 0,
            bass_phase: 0,
            lead_phase: 0,
            voices: [Voice::SILENT; 3],
            next_voice: 0,
            lfsr: 0x1357_9BDF,
        }
    }

    #[must_use]
    pub const fn sound_toggle(&self) -> SoundToggle {
        self.sound
    }

    pub fn toggle_mute(&mut self) -> SoundToggle {
        self.sound = self.sound.toggled();
        self.sound
    }

    pub fn set_racing_state(&mut self, active: bool, speed_kmh: u16, boosting: bool) {
        self.racing_audio = active;
        if active {
            let base = 95 + (u32::from(speed_kmh) * 28) / 100;
            self.turbine_freq_hz = if boosting { base + 140 } else { base };
            self.turbine_gain = if boosting { 1_750 } else { 1_150 };
        } else {
            self.turbine_gain = 0;
        }
    }

    pub fn trigger(&mut self, sfx: ZeroSfx) {
        if !self.sound.is_on() {
            return;
        }
        let idx = self.next_voice;
        self.next_voice = (self.next_voice + 1) % self.voices.len();
        let v = &mut self.voices[idx];
        match sfx {
            ZeroSfx::UiMove => v.trigger(520, 40, 45, 2_400, false),
            ZeroSfx::UiConfirm => v.trigger(660, 140, 100, 3_000, false),
            ZeroSfx::CountdownBeep => v.trigger(440, 0, 140, 3_600, false),
            ZeroSfx::CountdownGo => v.trigger(880, 60, 260, 4_200, false),
            ZeroSfx::Dash => v.trigger(480, 190, 220, 4_000, false),
            ZeroSfx::Boost => v.trigger(320, 160, 300, 3_800, true),
            ZeroSfx::Jump => v.trigger(300, 220, 200, 3_200, false),
            ZeroSfx::PitCharge => v.trigger(720, 90, 90, 2_400, false),
            ZeroSfx::WallSpark => v.trigger(900, -180, 85, 3_200, true),
            ZeroSfx::Collision => v.trigger(220, -60, 110, 3_800, true),
            ZeroSfx::Explode => v.trigger(160, -25, 420, 5_600, true),
            ZeroSfx::LapChime => v.trigger(784, 120, 220, 3_800, false),
            ZeroSfx::FinishFanfare => v.trigger(523, 180, 380, 4_200, false),
        }
    }
}

impl Default for BadgerZeroSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerZeroSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if !self.sound.is_on() {
            out.fill([0, 0]);
            return;
        }

        const STEP_SAMPLES: u32 = SAMPLE_RATE / 8; // 120 BPM sixteenth-note drive

        for frame in out.iter_mut() {
            let mut left: i32 = 0;
            let mut right: i32 = 0;

            // Continuous anti-gravity turbine hum + driving synth soundtrack while racing.
            if self.racing_audio {
                let t_step =
                    ((u64::from(self.turbine_freq_hz) << 32) / u64::from(SAMPLE_RATE)) as u32;
                self.turbine_phase = self.turbine_phase.wrapping_add(t_step);
                // Sawtooth turbine wave
                let tri = ((self.turbine_phase >> 17) as i32) - 16_384;
                let turb = (tri * self.turbine_gain) >> 14;
                left += turb;
                right += turb;

                // Driving bass + lead sequencer
                self.music_sample_counter += 1;
                if self.music_sample_counter >= STEP_SAMPLES {
                    self.music_sample_counter = 0;
                    self.music_step = (self.music_step + 1) % BASS_SEQ.len();
                }

                let bass_hz = u32::from(BASS_SEQ[self.music_step]);
                let b_step = ((u64::from(bass_hz) << 32) / u64::from(SAMPLE_RATE)) as u32;
                self.bass_phase = self.bass_phase.wrapping_add(b_step);
                let bass = if self.bass_phase < 0x6000_0000 {
                    950
                } else {
                    -950
                };
                left += bass;
                right += bass;

                let lead_hz = u32::from(LEAD_SEQ[self.music_step]);
                if lead_hz > 0 {
                    let l_step = ((u64::from(lead_hz) << 32) / u64::from(SAMPLE_RATE)) as u32;
                    self.lead_phase = self.lead_phase.wrapping_add(l_step);
                    let lead = if self.lead_phase < 0x4000_0000 {
                        750
                    } else {
                        -750
                    };
                    left += (lead * 11) / 10;
                    right += (lead * 9) / 10;
                }
            }

            // One-shot SFX voices.
            for (idx, voice) in self.voices.iter_mut().enumerate() {
                let s = voice.next_sample(&mut self.lfsr);
                if idx == 0 {
                    left += s;
                    right += (s * 8) / 10;
                } else if idx == 1 {
                    left += (s * 8) / 10;
                    right += s;
                } else {
                    left += s;
                    right += s;
                }
            }

            frame[0] = left.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            frame[1] = right.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        }
    }
}
