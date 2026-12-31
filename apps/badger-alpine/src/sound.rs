//! 48 kHz zero-heap integer stereo alpine wind, ski-carve snow hiss, and arcade SFX synthesizer
//! implementing [`badger_abi::AudioSource`] (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-float).

use badger_abi::AudioSource;

/// Toggle state for game audio output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio enabled.
    Enabled,
    /// Audio muted (synthesizer outputs silence).
    Muted,
}

/// One-shot sound effects triggered by alpine gameplay events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlpineSfx {
    /// Passing cleanly through a slalom gate (combo scales pitch).
    SlalomGate { combo: u8 },
    /// Launching off a jump ramp or hopping over an obstacle.
    Jump,
    /// Landing back on the snow after a jump.
    Land,
    /// Sliding across a high-speed glazed ice patch.
    IceGlide,
    /// Crashing into a pine tree or alpine boulder.
    Crash,
    /// Crossing the alpine finish arch.
    Finish,
    /// Losing the last life.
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
    step_idx: u8,
}

impl SfxVoice {
    const KIND_NONE: u8 = 0;
    const KIND_GATE: u8 = 1;
    const KIND_JUMP: u8 = 2;
    const KIND_LAND: u8 = 3;
    const KIND_ICE: u8 = 4;
    const KIND_CRASH: u8 = 5;
    const KIND_FINISH: u8 = 6;
    const KIND_GAMEOVER: u8 = 7;

    const fn silent() -> Self {
        Self {
            kind: Self::KIND_NONE,
            phase: 0,
            freq_hz: 440,
            remaining_samples: 0,
            total_samples: 1,
            gain: 0,
            step_idx: 0,
        }
    }

    fn trigger(&mut self, sfx: AlpineSfx) {
        self.phase = 0;
        self.step_idx = 0;
        match sfx {
            AlpineSfx::SlalomGate { combo } => {
                let c = (combo.min(8)) as u32;
                self.kind = Self::KIND_GATE;
                self.freq_hz = 520 + c * 65;
                self.total_samples = 7_200; // 150 ms
                self.remaining_samples = self.total_samples;
                self.gain = 5_500;
            }
            AlpineSfx::Jump => {
                self.kind = Self::KIND_JUMP;
                self.freq_hz = 220;
                self.total_samples = 6_400; // 133 ms
                self.remaining_samples = self.total_samples;
                self.gain = 4_200;
            }
            AlpineSfx::Land => {
                self.kind = Self::KIND_LAND;
                self.freq_hz = 110;
                self.total_samples = 3_600; // 75 ms
                self.remaining_samples = self.total_samples;
                self.gain = 4_800;
            }
            AlpineSfx::IceGlide => {
                self.kind = Self::KIND_ICE;
                self.freq_hz = 1_120;
                self.total_samples = 4_800; // 100 ms
                self.remaining_samples = self.total_samples;
                self.gain = 2_800;
            }
            AlpineSfx::Crash => {
                self.kind = Self::KIND_CRASH;
                self.freq_hz = 140;
                self.total_samples = 14_400; // 300 ms
                self.remaining_samples = self.total_samples;
                self.gain = 7_200;
            }
            AlpineSfx::Finish => {
                self.kind = Self::KIND_FINISH;
                self.freq_hz = 523;
                self.total_samples = 28_800; // 600 ms arpeggio
                self.remaining_samples = self.total_samples;
                self.gain = 6_000;
            }
            AlpineSfx::GameOver => {
                self.kind = Self::KIND_GAMEOVER;
                self.freq_hz = 330;
                self.total_samples = 24_000; // 500 ms descending
                self.remaining_samples = self.total_samples;
                self.gain = 5_800;
            }
        }
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining_samples == 0 || self.kind == Self::KIND_NONE {
            return 0;
        }
        let elapsed = self.total_samples - self.remaining_samples;
        let env = ((self.remaining_samples as i64 * self.gain as i64)
            / (self.total_samples.max(1) as i64)) as i32;
        self.remaining_samples -= 1;

        let freq = match self.kind {
            Self::KIND_GATE => {
                if elapsed > self.total_samples / 2 {
                    (self.freq_hz * 5) / 4
                } else {
                    self.freq_hz
                }
            }
            Self::KIND_JUMP => self.freq_hz + (elapsed / 24),
            Self::KIND_LAND => self.freq_hz.saturating_sub(elapsed / 90).max(55),
            Self::KIND_ICE => self.freq_hz + ((elapsed / 60) & 0x7F) * 4,
            Self::KIND_CRASH => self.freq_hz.saturating_sub(elapsed / 200).max(40),
            Self::KIND_FINISH => {
                const NOTES: [u32; 4] = [523, 659, 784, 1046];
                let idx = ((elapsed * 4) / self.total_samples.max(1)).min(3) as usize;
                NOTES[idx]
            }
            Self::KIND_GAMEOVER => {
                const NOTES: [u32; 4] = [392, 349, 311, 261];
                let idx = ((elapsed * 4) / self.total_samples.max(1)).min(3) as usize;
                NOTES[idx]
            }
            _ => 440,
        };

        // 32-bit phase accumulator at 48 kHz: step = freq * 2^32 / 48000 ≈ freq * 89478
        self.phase = self.phase.wrapping_add(freq.wrapping_mul(89_478));
        let square = if (self.phase & 0x8000_0000) != 0 {
            env
        } else {
            -env
        };

        match self.kind {
            Self::KIND_CRASH => (square / 2) + ((noise * env) >> 14),
            Self::KIND_LAND => ((noise * env) >> 15) + (square / 2),
            Self::KIND_ICE => (square / 3) + ((noise * env) >> 16),
            _ => square,
        }
    }
}

/// Pure integer 48 kHz stereo synthesizer for Badger Alpine.
#[derive(Clone, Copy, Debug)]
pub struct BadgerAlpineSynth {
    toggle: SoundToggle,
    active: bool,
    speed_norm: u8,
    carve_norm: u8,
    airborne: bool,
    lfsr: u32,
    lp_wind: i32,
    lp_carve: i32,
    voice: SfxVoice,
}

impl Default for BadgerAlpineSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl BadgerAlpineSynth {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            active: false,
            speed_norm: 0,
            carve_norm: 0,
            airborne: false,
            lfsr: 0xACE1_BEEF,
            lp_wind: 0,
            lp_carve: 0,
            voice: SfxVoice::silent(),
        }
    }

    /// Returns whether audio is enabled or muted.
    #[must_use]
    pub const fn toggle_state(&self) -> SoundToggle {
        self.toggle
    }

    /// Toggles mute state.
    pub fn toggle_mute(&mut self) {
        self.toggle = match self.toggle {
            SoundToggle::Enabled => SoundToggle::Muted,
            SoundToggle::Muted => SoundToggle::Enabled,
        };
    }

    /// Updates continuous wind and ski-edge carving snow hiss parameters (`0..=255`).
    pub fn update_motion(&mut self, active: bool, speed_norm: u8, carve_norm: u8, airborne: bool) {
        self.active = active;
        self.speed_norm = speed_norm;
        self.carve_norm = carve_norm;
        self.airborne = airborne;
    }

    /// Triggers a one-shot gameplay sound effect.
    pub fn trigger(&mut self, sfx: AlpineSfx) {
        self.voice.trigger(sfx);
    }

    fn next_noise(&mut self) -> i32 {
        let mut x = self.lfsr;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.lfsr = x;
        ((x & 0x7FFF) as i32) - 16_384
    }
}

impl AudioSource for BadgerAlpineSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle == SoundToggle::Muted {
            return;
        }

        for frame in out.iter_mut() {
            let noise = self.next_noise();
            let sfx = self.voice.next_sample(noise);

            let (wind_l, wind_r) = if self.active {
                // Soft low-passed alpine wind rushing past the helmet.
                self.lp_wind += (noise - self.lp_wind) >> 5;
                let wind_gain = (self.speed_norm as i32 * 24) >> 4;
                let wind = (self.lp_wind * wind_gain) >> 12;

                // Crisp band-passed snow-edge carving hiss when skis bite the snow.
                let carve = if self.airborne {
                    0
                } else {
                    self.lp_carve += (noise - self.lp_carve) >> 2;
                    let hp = noise - self.lp_carve;
                    let carve_gain = ((self.carve_norm as i32) * (self.speed_norm as i32)) >> 8;
                    (hp * carve_gain) >> 10
                };
                (wind + carve, wind - (carve / 2))
            } else {
                (0, 0)
            };

            let left = (i32::from(frame[0]) + sfx + wind_l).clamp(-28_000, 28_000) as i16;
            let right = (i32::from(frame[1]) + sfx + wind_r).clamp(-28_000, 28_000) as i16;
            frame[0] = left;
            frame[1] = right;
        }
    }
}
