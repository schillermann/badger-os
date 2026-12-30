//! Authentic 1980 Namco WSG-style 3-voice integer wavetable synthesizer for [`crate::BadgerMazeSession`]
//! (`#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap, zero-float, `48 kHz` stereo PCM).

use badger_abi::{AudioSource, AUDIO_SAMPLE_RATE_HZ};

/// 32-sample Namco WSG-inspired rich harmonic lead waveform.
const WAVE_LEAD: [i8; 32] = [
    0, 38, 72, 98, 114, 118, 110, 92, 68, 42, 20, 6, 2, 10, 26, 42, 50, 42, 24, -4, -36, -68, -94,
    -112, -120, -118, -108, -90, -68, -46, -24, -10,
];

/// 32-sample warm rounded bass waveform.
const WAVE_BASS: [i8; 32] = [
    0, 22, 44, 64, 82, 98, 110, 118, 122, 118, 110, 98, 82, 64, 44, 22, 0, -22, -44, -64, -82, -98,
    -110, -118, -122, -118, -110, -98, -82, -64, -44, -22,
];

/// 32-sample smooth triangle waveform for background sirens & glides.
const WAVE_TRI: [i8; 32] = [
    0, 16, 32, 48, 64, 80, 96, 112, 127, 112, 96, 80, 64, 48, 32, 16, 0, -16, -32, -48, -64, -80,
    -96, -112, -127, -112, -96, -80, -64, -48, -32, -16,
];

// Note frequencies (Hz) for the classic B-major Badger Maze opening theme.
const B2: u16 = 123;
const C3: u16 = 131;
const FS3: u16 = 185;
const G3: u16 = 196;
const A3: u16 = 220;
const B3: u16 = 247;
const B4: u16 = 494;
const C5: u16 = 523;
const DS5: u16 = 622;
const E5: u16 = 659;
const F5: u16 = 698;
const FS5: u16 = 740;
const G5: u16 = 784;
const GS5: u16 = 831;
const A5: u16 = 880;
const B5: u16 = 988;
const C6: u16 = 1047;

/// Complete 64-step classic Badger Maze start jingle `(lead_hz, bass_hz)` (64 × 65 ms ≈ 4.16 s).
const INTRO_MELODY: [(u16, u16); 64] = [
    // Bar 1 (B major)
    (B4, B2),
    (0, B2),
    (B5, B2),
    (0, FS3),
    (FS5, FS3),
    (0, FS3),
    (DS5, B2),
    (B5, B2),
    (FS5, B2),
    (FS5, FS3),
    (0, FS3),
    (DS5, FS3),
    (DS5, B2),
    (0, B2),
    (0, B2),
    (0, FS3),
    // Bar 2 (C major)
    (C5, C3),
    (0, C3),
    (C6, C3),
    (0, G3),
    (G5, G3),
    (0, G3),
    (E5, C3),
    (C6, C3),
    (G5, C3),
    (G5, G3),
    (0, G3),
    (E5, G3),
    (E5, C3),
    (0, C3),
    (0, C3),
    (0, G3),
    // Bar 3 (B major)
    (B4, B2),
    (0, B2),
    (B5, B2),
    (0, FS3),
    (FS5, FS3),
    (0, FS3),
    (DS5, B2),
    (B5, B2),
    (FS5, B2),
    (FS5, FS3),
    (0, FS3),
    (DS5, FS3),
    (DS5, B2),
    (0, B2),
    (0, B2),
    (0, FS3),
    // Bar 4 (Chromatic climb to B5)
    (DS5, FS3),
    (E5, FS3),
    (F5, FS3),
    (0, G3),
    (F5, G3),
    (FS5, G3),
    (G5, G3),
    (0, A3),
    (G5, A3),
    (GS5, A3),
    (A5, A3),
    (0, B3),
    (B5, B3),
    (B5, B3),
    (0, B3),
    (0, 0),
];

const INTRO_STEP_SAMPLES: u32 = 3_120; // 65 ms per 16th-note step (~4.16 s full arcade intro)
const CHOMP_SAMPLES: u32 = 3_360; // 70 ms per waka
const EAT_GHOST_SAMPLES: u32 = 11_520; // 240 ms rising sweep
const EAT_FRUIT_SAMPLES: u32 = 8_640; // 180 ms arpeggio
const EXTRA_LIFE_SAMPLES: u32 = 24_000; // 500 ms chime
const DEATH_SAMPLES: u32 = 52_800; // 1.1 s classic descending death glide
const LEVEL_CLEAR_SAMPLES: u32 = 28_800; // 600 ms fanfare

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

/// Alternating "wa-ka" chomp sweep direction (replaces naked `chomp_toggle: bool`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChompSide {
    Up,
    Down,
}

impl ChompSide {
    const fn next(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
        }
    }

    const fn effect(self) -> SoundEffect {
        match self {
            Self::Up => SoundEffect::ChompUp,
            Self::Down => SoundEffect::ChompDown,
        }
    }
}

/// Single fixed-point wavetable oscillator.
#[derive(Clone, Copy, Debug, Default)]
struct Oscillator {
    phase: u32,
}

impl Oscillator {
    const fn new() -> Self {
        Self { phase: 0 }
    }

    fn step(&mut self, table: &[i8; 32], hz: u16, vol: u16) -> i32 {
        if hz == 0 || vol == 0 {
            return 0;
        }
        let inc = (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32;
        self.phase = self.phase.wrapping_add(inc);
        let sample = table[(self.phase >> 27) as usize] as i32;
        (sample * vol as i32) >> 1
    }
}

/// Continuous background arcade ambience mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmbienceMode {
    Silent,
    /// Classic subtle pitch-gliding maze siren (`intensity`: 0..=4 increases as dots disappear).
    Siren {
        intensity: u8,
    },
    /// Fast warbling frightened blue-ghost power mode.
    Frightened,
    /// High-pitched retreating ghost eyes warble.
    EyesRetreat,
}

/// Cohesive continuous background siren/warble voice.
#[derive(Clone, Copy, Debug)]
struct AmbienceVoice {
    osc: Oscillator,
    lfo: u32,
    mode: AmbienceMode,
}

impl AmbienceVoice {
    const fn silent() -> Self {
        Self {
            osc: Oscillator::new(),
            lfo: 0,
            mode: AmbienceMode::Silent,
        }
    }

    fn set_mode(&mut self, mode: AmbienceMode) {
        self.mode = mode;
    }

    fn next_sample(&mut self) -> i32 {
        let (hz, vol) = match self.mode {
            AmbienceMode::Silent => return 0,
            AmbienceMode::Siren { intensity } => {
                let level = intensity.min(4);
                self.lfo = self
                    .lfo
                    .wrapping_add(120_000u32 + u32::from(level) * 28_000);
                let tri = lfo_triangle_0_255(self.lfo);
                let base = 240u16 + u16::from(level) * 35;
                (base + ((u32::from(tri) * 180) >> 8) as u16, 32)
            }
            AmbienceMode::Frightened => {
                self.lfo = self.lfo.wrapping_add(580_000);
                let tri = lfo_triangle_0_255(self.lfo);
                (175u16 + ((u32::from(tri) * 165) >> 8) as u16, 46)
            }
            AmbienceMode::EyesRetreat => {
                self.lfo = self.lfo.wrapping_add(920_000);
                let tri = lfo_triangle_0_255(self.lfo);
                (860u16 + ((u32::from(tri) * 560) >> 8) as u16, 42)
            }
        };
        self.osc.step(&WAVE_TRI, hz, vol)
    }
}

/// One-shot arcade sound effect triggered by game events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundEffect {
    Intro,
    ChompUp,
    ChompDown,
    EatGhost,
    EatFruit,
    ExtraLife,
    Death,
    LevelClear,
}

impl SoundEffect {
    const fn priority(self) -> u8 {
        match self {
            Self::ChompUp | Self::ChompDown => 1,
            Self::EatFruit => 2,
            Self::EatGhost => 3,
            Self::ExtraLife => 4,
            Self::Intro => 5,
            Self::LevelClear => 6,
            Self::Death => 7,
        }
    }

    const fn suppresses_ambience(self) -> bool {
        matches!(self, Self::Intro | Self::Death | Self::LevelClear)
    }
}

/// Instantaneous 2-voice pitch & envelope sample evaluated by [`ActiveEffect`].
#[derive(Clone, Copy)]
struct EffectFrame {
    lead_hz: u16,
    lead_vol: u16,
    bass_hz: u16,
    bass_vol: u16,
}

impl EffectFrame {
    const fn lead_only(lead_hz: u16, lead_vol: u16) -> Self {
        Self {
            lead_hz,
            lead_vol,
            bass_hz: 0,
            bass_vol: 0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ActiveEffect {
    effect: SoundEffect,
    elapsed: u32,
    total: u32,
}

impl ActiveEffect {
    const fn start(effect: SoundEffect) -> Self {
        let total = match effect {
            SoundEffect::Intro => INTRO_STEP_SAMPLES * (INTRO_MELODY.len() as u32),
            SoundEffect::ChompUp | SoundEffect::ChompDown => CHOMP_SAMPLES,
            SoundEffect::EatGhost => EAT_GHOST_SAMPLES,
            SoundEffect::EatFruit => EAT_FRUIT_SAMPLES,
            SoundEffect::ExtraLife => EXTRA_LIFE_SAMPLES,
            SoundEffect::Death => DEATH_SAMPLES,
            SoundEffect::LevelClear => LEVEL_CLEAR_SAMPLES,
        };
        Self {
            effect,
            elapsed: 0,
            total,
        }
    }

    const fn is_finished(&self) -> bool {
        self.elapsed >= self.total
    }

    fn next_frame(&mut self) -> EffectFrame {
        let frame = self.evaluate();
        self.elapsed = self.elapsed.saturating_add(1);
        frame
    }

    fn evaluate(&self) -> EffectFrame {
        let elapsed = self.elapsed;
        let total = self.total.max(1);
        match self.effect {
            SoundEffect::Intro => {
                let step = (elapsed / INTRO_STEP_SAMPLES) as usize;
                let in_step = elapsed % INTRO_STEP_SAMPLES;
                let lead_vol = if in_step > INTRO_STEP_SAMPLES - 450 {
                    28
                } else {
                    88
                };
                let (lead_hz, bass_hz) = INTRO_MELODY.get(step).copied().unwrap_or((0, 0));
                EffectFrame {
                    lead_hz,
                    lead_vol,
                    bass_hz,
                    bass_vol: if bass_hz > 0 { 66 } else { 0 },
                }
            }
            SoundEffect::ChompUp => {
                let t = (elapsed * 256) / total;
                EffectFrame::lead_only(
                    230 + ((t * 360) >> 8) as u16,
                    envelope_fade(elapsed, total, 92),
                )
            }
            SoundEffect::ChompDown => {
                let t = (elapsed * 256) / total;
                EffectFrame::lead_only(
                    590u16.saturating_sub(((t * 360) >> 8) as u16),
                    envelope_fade(elapsed, total, 92),
                )
            }
            SoundEffect::EatGhost => {
                let t = (elapsed * 256) / total;
                EffectFrame::lead_only(
                    290 + ((t * 1180) >> 8) as u16,
                    envelope_fade(elapsed, total, 108),
                )
            }
            SoundEffect::EatFruit => {
                const NOTES: [u16; 4] = [523, 784, 1047, 1319];
                let idx = ((elapsed * 4) / total).min(3) as usize;
                EffectFrame::lead_only(NOTES[idx], envelope_fade(elapsed, total, 96))
            }
            SoundEffect::ExtraLife => {
                const NOTES: [u16; 6] = [1319, 1568, 1976, 1319, 1568, 1976];
                let idx = ((elapsed * 6) / total).min(5) as usize;
                let step_len = (total / 6).max(1);
                let vol = if (elapsed % step_len) > step_len * 3 / 4 {
                    0
                } else {
                    96
                };
                EffectFrame::lead_only(NOTES[idx], vol)
            }
            SoundEffect::Death => {
                let glide_end = (total * 82) / 100;
                if elapsed < glide_end {
                    let seg_len = (glide_end / 6).max(1);
                    let seg = (elapsed / seg_len).min(5);
                    let t = ((elapsed % seg_len) * 256) / seg_len;
                    let start_hz = 640u16.saturating_sub((seg as u16) * 68);
                    let delta = if t < 160 {
                        ((t * 130) / 160) as u16
                    } else {
                        130u16.saturating_sub((((t - 160) * 60) / 96) as u16)
                    };
                    EffectFrame::lead_only(start_hz.saturating_sub(delta).max(110), 100)
                } else {
                    let tail = elapsed - glide_end;
                    let half = ((total - glide_end) / 2).max(1);
                    let in_pop = tail % half;
                    let t = (in_pop * 256) / half;
                    let vol = if in_pop > (half * 3) / 4 { 0 } else { 104 };
                    EffectFrame::lead_only(170 + ((t * 420) >> 8) as u16, vol)
                }
            }
            SoundEffect::LevelClear => {
                const NOTES: [u16; 5] = [523, 659, 784, 1047, 1319];
                let idx = ((elapsed * 5) / total).min(4) as usize;
                EffectFrame {
                    lead_hz: NOTES[idx],
                    lead_vol: envelope_fade(elapsed, total, 100),
                    bass_hz: B3,
                    bass_vol: 52,
                }
            }
        }
    }
}

/// Zero-heap, pure-integer 3-voice Badger Maze arcade synthesizer implementing [`AudioSource`]
/// (strictly 5 cohesive attributes).
#[derive(Clone, Copy, Debug)]
pub struct BadgerMazeSynth {
    lead: Oscillator,
    bass: Oscillator,
    ambience: AmbienceVoice,
    active: Option<ActiveEffect>,
    controls: SynthControls,
}

#[derive(Clone, Copy, Debug)]
struct SynthControls {
    chomp: ChompSide,
    toggle: SoundToggle,
}

impl BadgerMazeSynth {
    /// Creates a new synthesizer with the classic Badger Maze intro queued and `toggle` mute state.
    #[must_use]
    pub const fn with_intro(toggle: SoundToggle) -> Self {
        Self {
            lead: Oscillator::new(),
            bass: Oscillator::new(),
            ambience: AmbienceVoice::silent(),
            active: Some(ActiveEffect::start(SoundEffect::Intro)),
            controls: SynthControls {
                chomp: ChompSide::Up,
                toggle,
            },
        }
    }

    /// Current local [`SoundToggle`].
    #[must_use]
    pub const fn toggle(&self) -> SoundToggle {
        self.controls.toggle
    }

    /// Toggles local sound mute state.
    pub fn flip_mute(&mut self) {
        self.controls.toggle = self.controls.toggle.toggled();
    }

    /// Updates continuous background ambience mode.
    pub fn set_ambience(&mut self, mode: AmbienceMode) {
        self.ambience.set_mode(mode);
    }

    /// Triggers alternating "waka-waka" dot-eating sound.
    pub fn play_chomp(&mut self) {
        let fx = self.controls.chomp.effect();
        self.controls.chomp = self.controls.chomp.next();
        self.trigger(fx);
    }

    /// Triggers a priority-aware arcade [`SoundEffect`].
    pub fn trigger(&mut self, effect: SoundEffect) {
        if let Some(cur) = self.active {
            if effect.priority() < cur.effect.priority() {
                return;
            }
        }
        self.active = Some(ActiveEffect::start(effect));
    }

    fn next_sample(&mut self) -> i16 {
        if self.controls.toggle.is_muted() {
            return 0;
        }
        let mut mix: i32 = 0;
        let mut suppress_ambience = false;

        if let Some(mut fx) = self.active {
            suppress_ambience = fx.effect.suppresses_ambience();
            let frame = fx.next_frame();
            mix += self.lead.step(&WAVE_LEAD, frame.lead_hz, frame.lead_vol);
            mix += self.bass.step(&WAVE_BASS, frame.bass_hz, frame.bass_vol);
            self.active = if fx.is_finished() { None } else { Some(fx) };
        }

        if !suppress_ambience {
            mix += self.ambience.next_sample();
        }

        mix.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
    }
}

impl AudioSource for BadgerMazeSynth {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        for frame in out.iter_mut() {
            let s = self.next_sample();
            *frame = [s, s];
        }
    }
}

const fn envelope_fade(elapsed: u32, total: u32, peak: u16) -> u16 {
    if total == 0 || elapsed >= total {
        return 0;
    }
    let rem = total - elapsed;
    let fade = total / 4;
    if fade > 0 && rem < fade {
        ((rem * (peak as u32)) / fade) as u16
    } else {
        peak
    }
}

const fn lfo_triangle_0_255(phase: u32) -> u8 {
    let top = (phase >> 23) as u16;
    if top < 256 {
        top as u8
    } else {
        (511 - top) as u8
    }
}
