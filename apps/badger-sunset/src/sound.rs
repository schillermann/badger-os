//! 48 kHz zero-heap integer stereo 80s Synthwave car radio (3 selectable stations), sports-car
//! engine & tire-screech synth, and arcade SFX implementing [`badger_abi::AudioSource`]
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-float).

use badger_abi::AudioSource;

/// Audio output mute toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundToggle {
    /// Audio enabled.
    Enabled,
    /// Audio muted (synthesizer outputs silence).
    Muted,
}

/// Selectable 80s car radio stations (original procedural synthwave tracks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RadioStation {
    /// Uplifting 132 BPM sunset synthwave lead + driving octave bass.
    SunsetCruise = 0,
    /// Breezy 124 BPM coastal FM arpeggio + warm bassline.
    CoastlineBreeze = 1,
    /// Pulsing 138 BPM midnight outrun minor-key synth drive.
    NeonMidnight = 2,
    /// Radio off (engine roar & arcade SFX only).
    Off = 3,
}

impl RadioStation {
    /// Cycles to the next radio station (`SunsetCruise -> CoastlineBreeze -> NeonMidnight -> Off`).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::SunsetCruise => Self::CoastlineBreeze,
            Self::CoastlineBreeze => Self::NeonMidnight,
            Self::NeonMidnight => Self::Off,
            Self::Off => Self::SunsetCruise,
        }
    }

    /// Short uppercase station name for the HUD sidebar.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SunsetCruise => "FM1 CRUISE",
            Self::CoastlineBreeze => "FM2 BREEZE",
            Self::NeonMidnight => "FM3 NEON",
            Self::Off => "RADIO OFF",
        }
    }

    /// Samples per 16th-note step at 48 kHz.
    const fn step_samples(self) -> u32 {
        match self {
            Self::SunsetCruise => 5_454,    // ~132 BPM
            Self::CoastlineBreeze => 5_806, // ~124 BPM
            Self::NeonMidnight => 5_217,    // ~138 BPM
            Self::Off => 6_000,
        }
    }
}

/// One-shot sound effects triggered by gameplay events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SunsetSfx {
    /// Crossing a stage checkpoint arch (`+TIME BONUS`).
    Checkpoint,
    /// Shifting between LOW and HIGH gear.
    GearShift { high: bool },
    /// Cleanly overtaking an NPC traffic car at speed.
    Overtake,
    /// Colliding with traffic or a roadside obstacle.
    Crash,
    /// Tuning the car radio to another FM station.
    RadioTune,
    /// Countdown timer warning beep (< 10 seconds remaining).
    TimeWarning,
    /// Crossing a Tier-5 Goal arch (`A..E`).
    Finish,
    /// Timer hit zero (`TIME UP`).
    GameOver,
}

/// FM1 Sunset Cruise — 16-step uplifting synthwave melody (Hz, 0 = rest).
const FM1_LEAD: [u16; 16] = [
    523, 0, 659, 587, 523, 0, 784, 659, 587, 0, 659, 523, 440, 0, 494, 523,
];
const FM1_BASS: [u16; 16] = [
    131, 262, 131, 262, 147, 294, 147, 294, 110, 220, 110, 220, 98, 196, 110, 123,
];

/// FM2 Coastline Breeze — 16-step bright coastal arpeggio (Hz, 0 = rest).
const FM2_LEAD: [u16; 16] = [
    587, 659, 740, 880, 0, 740, 659, 587, 494, 587, 659, 740, 880, 0, 740, 659,
];
const FM2_BASS: [u16; 16] = [
    147, 147, 220, 147, 165, 165, 247, 165, 123, 123, 185, 123, 110, 110, 165, 131,
];

/// FM3 Neon Midnight — 16-step pulsing minor-key outrun synth (Hz, 0 = rest).
const FM3_LEAD: [u16; 16] = [
    440, 0, 523, 0, 659, 587, 523, 440, 392, 0, 494, 0, 587, 523, 494, 392,
];
const FM3_BASS: [u16; 16] = [
    110, 110, 220, 110, 110, 110, 220, 110, 98, 98, 196, 98, 87, 87, 175, 98,
];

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
    const KIND_CHECKPOINT: u8 = 1;
    const KIND_SHIFT: u8 = 2;
    const KIND_OVERTAKE: u8 = 3;
    const KIND_CRASH: u8 = 4;
    const KIND_RADIO: u8 = 5;
    const KIND_WARN: u8 = 6;
    const KIND_FINISH: u8 = 7;
    const KIND_GAMEOVER: u8 = 8;

    const fn silent() -> Self {
        Self {
            kind: Self::KIND_NONE,
            phase: 0,
            freq_hz: 440,
            remaining_samples: 0,
            total_samples: 1,
            gain: 0,
        }
    }

    fn trigger(&mut self, sfx: SunsetSfx) {
        self.phase = 0;
        match sfx {
            SunsetSfx::Checkpoint => {
                self.kind = Self::KIND_CHECKPOINT;
                self.freq_hz = 523;
                self.total_samples = 24_000; // 500 ms fanfare
                self.remaining_samples = self.total_samples;
                self.gain = 5_800;
            }
            SunsetSfx::GearShift { high } => {
                self.kind = Self::KIND_SHIFT;
                self.freq_hz = if high { 420 } else { 280 };
                self.total_samples = 3_200;
                self.remaining_samples = self.total_samples;
                self.gain = 3_600;
            }
            SunsetSfx::Overtake => {
                self.kind = Self::KIND_OVERTAKE;
                self.freq_hz = 660;
                self.total_samples = 5_400;
                self.remaining_samples = self.total_samples;
                self.gain = 3_200;
            }
            SunsetSfx::Crash => {
                self.kind = Self::KIND_CRASH;
                self.freq_hz = 95;
                self.total_samples = 16_000;
                self.remaining_samples = self.total_samples;
                self.gain = 7_000;
            }
            SunsetSfx::RadioTune => {
                self.kind = Self::KIND_RADIO;
                self.freq_hz = 880;
                self.total_samples = 4_800;
                self.remaining_samples = self.total_samples;
                self.gain = 3_200;
            }
            SunsetSfx::TimeWarning => {
                self.kind = Self::KIND_WARN;
                self.freq_hz = 988;
                self.total_samples = 3_600;
                self.remaining_samples = self.total_samples;
                self.gain = 4_200;
            }
            SunsetSfx::Finish => {
                self.kind = Self::KIND_FINISH;
                self.freq_hz = 523;
                self.total_samples = 36_000;
                self.remaining_samples = self.total_samples;
                self.gain = 6_000;
            }
            SunsetSfx::GameOver => {
                self.kind = Self::KIND_GAMEOVER;
                self.freq_hz = 392;
                self.total_samples = 28_000;
                self.remaining_samples = self.total_samples;
                self.gain = 5_200;
            }
        }
    }

    fn next_sample(&mut self, noise: i32) -> i32 {
        if self.remaining_samples == 0 || self.kind == Self::KIND_NONE {
            return 0;
        }
        let elapsed = self.total_samples - self.remaining_samples;
        let env = ((self.remaining_samples as i64 * 256) / self.total_samples.max(1) as i64) as i32;
        self.remaining_samples -= 1;

        let freq = match self.kind {
            Self::KIND_CHECKPOINT => {
                let stage = (elapsed / 6_000).min(3);
                [523u32, 659, 784, 1_047][stage as usize]
            }
            Self::KIND_FINISH => {
                let stage = (elapsed / 6_000).min(5);
                [523u32, 659, 784, 1_047, 784, 1_047][stage as usize]
            }
            Self::KIND_GAMEOVER => {
                let stage = (elapsed / 7_000).min(3);
                [392u32, 349, 311, 262][stage as usize]
            }
            Self::KIND_SHIFT => self.freq_hz + (elapsed / 40),
            Self::KIND_OVERTAKE => self.freq_hz + (elapsed / 32),
            _ => self.freq_hz,
        };

        let inc = freq.saturating_mul(89_478);
        self.phase = self.phase.wrapping_add(inc);
        let sq = if (self.phase & 0x8000_0000) != 0 {
            1
        } else {
            -1
        };

        let raw = match self.kind {
            Self::KIND_CRASH => (noise * 3 + sq * 12_000) / 4,
            Self::KIND_RADIO => (noise / 2) + sq * 6_000,
            _ => sq * self.gain,
        };

        (raw * env) >> 8
    }
}

/// 48 kHz zero-heap stereo synthesizer for Badger Sunset.
#[derive(Clone, Copy, Debug)]
pub struct BadgerSunsetSynth {
    toggle: SoundToggle,
    station: RadioStation,
    engine_phase_a: u32,
    engine_phase_b: u32,
    lead_phase: u32,
    bass_phase: u32,
    step_sample_pos: u32,
    step_index: u8,
    rpm_hz: u16,
    screech_level: u8,
    offroad_level: u8,
    active: bool,
    noise_lfsr: u32,
    sfx: [SfxVoice; 2],
    next_voice: u8,
}

impl BadgerSunsetSynth {
    /// Creates an enabled synthesizer tuned to `FM1 CRUISE`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            toggle: SoundToggle::Enabled,
            station: RadioStation::SunsetCruise,
            engine_phase_a: 0,
            engine_phase_b: 0,
            lead_phase: 0,
            bass_phase: 0,
            step_sample_pos: 0,
            step_index: 0,
            rpm_hz: 62,
            screech_level: 0,
            offroad_level: 0,
            active: true,
            noise_lfsr: 0xACE1_9521,
            sfx: [SfxVoice::silent(), SfxVoice::silent()],
            next_voice: 0,
        }
    }

    /// Returns current mute toggle.
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.toggle
    }

    /// Toggles mute on/off.
    pub fn toggle_mute(&mut self) {
        self.toggle = match self.toggle {
            SoundToggle::Enabled => SoundToggle::Muted,
            SoundToggle::Muted => SoundToggle::Enabled,
        };
    }

    /// Returns the currently tuned car radio station.
    #[must_use]
    pub const fn station(&self) -> RadioStation {
        self.station
    }

    /// Switches to the next car radio station and plays a brief FM tuning chirp.
    pub fn cycle_station(&mut self) -> RadioStation {
        self.station = self.station.next();
        self.step_sample_pos = 0;
        self.step_index = 0;
        self.trigger(SunsetSfx::RadioTune);
        self.station
    }

    /// Sets the active radio station directly.
    pub fn set_station(&mut self, station: RadioStation) {
        self.station = station;
        self.step_sample_pos = 0;
        self.step_index = 0;
    }

    /// Updates continuous engine pitch, tire drift screech, and off-road gravel rumble.
    pub fn set_driving_state(
        &mut self,
        speed_kmh: u16,
        high_gear: bool,
        drifting: bool,
        offroad: bool,
        playing: bool,
    ) {
        self.active = playing;
        let base_rpm = if high_gear {
            58 + (speed_kmh * 55) / 100
        } else {
            66 + (speed_kmh * 88) / 100
        };
        self.rpm_hz = base_rpm.clamp(52, 260);
        self.screech_level = if playing && drifting && speed_kmh > 90 {
            180
        } else {
            0
        };
        self.offroad_level = if playing && offroad && speed_kmh > 30 {
            160
        } else {
            0
        };
    }

    /// Triggers a one-shot gameplay SFX.
    pub fn trigger(&mut self, sfx: SunsetSfx) {
        let idx = (self.next_voice & 1) as usize;
        self.sfx[idx].trigger(sfx);
        self.next_voice = self.next_voice.wrapping_add(1);
    }

    fn next_noise(&mut self) -> i32 {
        let mut x = self.noise_lfsr;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise_lfsr = if x == 0 { 0x1234_5678 } else { x };
        ((self.noise_lfsr as i32) >> 18).clamp(-16_000, 16_000)
    }

    fn sample_radio(&mut self, noise: i32) -> (i32, i32) {
        if !self.active || self.station == RadioStation::Off {
            return (0, 0);
        }
        let step_len = self.station.step_samples();
        self.step_sample_pos += 1;
        if self.step_sample_pos >= step_len {
            self.step_sample_pos = 0;
            self.step_index = (self.step_index + 1) & 15;
        }
        let idx = self.step_index as usize;
        let (lead_hz, bass_hz) = match self.station {
            RadioStation::SunsetCruise => (FM1_LEAD[idx], FM1_BASS[idx]),
            RadioStation::CoastlineBreeze => (FM2_LEAD[idx], FM2_BASS[idx]),
            RadioStation::NeonMidnight => (FM3_LEAD[idx], FM3_BASS[idx]),
            RadioStation::Off => (0, 0),
        };

        // Envelope decays smoothly within each 16th-note step.
        let note_env = ((step_len - self.step_sample_pos) * 256 / step_len) as i32;

        // Synth lead (pulse wave with slight stereo chorus).
        let lead = if lead_hz > 0 {
            let inc = u32::from(lead_hz).saturating_mul(89_478);
            self.lead_phase = self.lead_phase.wrapping_add(inc);
            let duty = if self.station == RadioStation::CoastlineBreeze {
                0x5000_0000
            } else {
                0x4000_0000
            };
            let wave = if self.lead_phase < duty {
                1_900
            } else {
                -1_900
            };
            (wave * note_env) >> 8
        } else {
            0
        };

        // Driving synthwave sawtooth bass.
        let bass = if bass_hz > 0 {
            let inc = u32::from(bass_hz).saturating_mul(89_478);
            self.bass_phase = self.bass_phase.wrapping_add(inc);
            let saw = ((self.bass_phase >> 20) as i32) - 2048;
            (saw * ((note_env + 96).min(256))) >> 9
        } else {
            0
        };

        // Classic 80s drum pulse: kick on 0/4/8/12, snappy snare noise on 4/12.
        let drum = if self.step_sample_pos < 900 {
            if (idx & 3) == 0 {
                let kick_env = (900 - self.step_sample_pos) as i32;
                let kick_wave = if ((self.step_sample_pos >> 4) & 1) == 0 {
                    1
                } else {
                    -1
                };
                (kick_wave * kick_env * 2) / 3
            } else if (idx & 3) == 2 && self.step_sample_pos < 420 {
                noise / 10 // crisp hi-hat tick
            } else {
                0
            }
        } else {
            0
        };
        let snare = if (idx == 4 || idx == 12) && self.step_sample_pos < 1_400 {
            let s_env = (1_400 - self.step_sample_pos) as i32;
            ((noise / 8) * s_env) / 1_400
        } else {
            0
        };

        let left = lead + bass + drum + snare;
        let right = (lead * 7) / 8 + bass + drum + snare;
        (left, right)
    }
}

impl Default for BadgerSunsetSynth {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioSource for BadgerSunsetSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if self.toggle == SoundToggle::Muted {
            out.fill([0, 0]);
            return;
        }

        for frame in out.iter_mut() {
            let noise = self.next_noise();

            // 1. Sports-car engine purr (dual detuned sawtooth oscillators).
            let engine = if self.active {
                let inc_a = u32::from(self.rpm_hz).saturating_mul(89_478);
                let inc_b = u32::from(self.rpm_hz + self.rpm_hz / 2).saturating_mul(89_478);
                self.engine_phase_a = self.engine_phase_a.wrapping_add(inc_a);
                self.engine_phase_b = self.engine_phase_b.wrapping_add(inc_b);
                let sa = ((self.engine_phase_a >> 21) as i32) - 1024;
                let sb = ((self.engine_phase_b >> 22) as i32) - 512;
                (sa + sb) * 3 / 4
            } else {
                0
            };

            // 2. Tire drift screech & off-road rumble.
            let tire = if self.screech_level > 0 {
                let tone = if ((self.engine_phase_b >> 26) & 1) == 0 {
                    1
                } else {
                    -1
                };
                ((noise / 10) + tone * 650) * i32::from(self.screech_level) / 256
            } else if self.offroad_level > 0 {
                (noise / 8) * i32::from(self.offroad_level) / 256
            } else {
                0
            };

            // 3. Car radio stereo synthwave music.
            let (radio_l, radio_r) = self.sample_radio(noise);

            // 4. One-shot SFX voices.
            let sfx = self.sfx[0].next_sample(noise) + self.sfx[1].next_sample(noise);

            let left = (engine + tire + radio_l + sfx).clamp(i16::MIN as i32, i16::MAX as i32);
            let right = (engine + tire + radio_r + sfx).clamp(i16::MIN as i32, i16::MAX as i32);
            frame[0] = left as i16;
            frame[1] = right as i16;
        }
    }
}
