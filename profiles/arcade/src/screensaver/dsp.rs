//! Shared zero-heap, `#![no_std]` stereo audio DSP building blocks for Badger Arcade screensavers:
//! - [`WaveTable`] for phase-accumulated wavetable lookup
//! - [`KickVoice`] for pitch-sweeping retro kick drums
//! - [`StereoPan`] & [`StereoSample`] for balanced stereo panning and `i16` output clamping.

use badger_abi::AUDIO_SAMPLE_RATE_HZ;

use super::canvas::VIRTUAL_WIDTH;

/// 32-entry smooth sine-like wave table shared across screensaver synths (`-127..=127`).
pub(super) const WAVE_TRI: [i16; 32] = [
    0, 24, 48, 70, 90, 106, 118, 125, 127, 125, 118, 106, 90, 70, 48, 24, 0, -24, -48, -70, -90,
    -106, -118, -125, -127, -125, -118, -106, -90, -70, -48, -24,
];

/// Converts frequency in Hz into a 32-bit phase accumulator increment at [`AUDIO_SAMPLE_RATE_HZ`].
#[inline]
pub(super) const fn freq_to_inc(hz: u16) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}

/// Converts a `u32` frequency in Hz into a 32-bit phase accumulator increment at [`AUDIO_SAMPLE_RATE_HZ`].
#[inline]
pub(super) const fn freq_u32_to_inc(hz: u32) -> u32 {
    (((hz as u64) << 32) / (AUDIO_SAMPLE_RATE_HZ as u64)) as u32
}

/// Immutable 32-entry wavetable with direct 32-bit phase lookup.
#[derive(Clone, Copy, Debug)]
pub(super) struct WaveTable(&'static [i16; 32]);

impl WaveTable {
    /// Smooth sine-like triangle wavetable (`-127..=127`).
    pub(super) const TRI: Self = Self(&WAVE_TRI);

    #[inline]
    pub(super) const fn new(samples: &'static [i16; 32]) -> Self {
        Self(samples)
    }

    /// Reads the wavetable value for a 32-bit phase accumulator.
    #[inline]
    pub(super) const fn sample(self, phase: u32) -> i32 {
        self.0[(phase >> 27) as usize] as i32
    }
}

/// Pitch-sweeping triangle kick-drum voice shared across rhythmic screensaver synths.
#[derive(Clone, Copy, Debug)]
pub(super) struct KickVoice {
    phase: u32,
    remaining: u32,
    duration: u32,
    base_hz: u16,
    sweep_hz: u16,
}

impl KickVoice {
    pub(super) const fn new(duration: u32, base_hz: u16, sweep_hz: u16) -> Self {
        Self {
            phase: 0,
            remaining: 0,
            duration,
            base_hz,
            sweep_hz,
        }
    }

    #[inline]
    pub(super) fn trigger(&mut self) {
        self.remaining = self.duration;
        self.phase = 0;
    }

    /// Advances one sample and returns the weighted kick wave (`gain` applied, `>> 8`).
    #[inline]
    pub(super) fn next_sample(&mut self, gain: i32) -> i32 {
        if self.remaining == 0 {
            return 0;
        }
        let rem = self.remaining;
        self.remaining -= 1;
        let hz = self.base_hz + ((u32::from(self.sweep_hz) * rem) / self.duration.max(1)) as u16;
        let env = (rem * 256) / self.duration.max(1);
        self.phase = self.phase.wrapping_add(freq_to_inc(hz));
        let wave = WaveTable::TRI.sample(self.phase);
        (wave * env as i32 * gain) >> 8
    }
}

/// Immutable stereo pan position in `0..=256` (`0` = left, `128` = center, `256` = right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StereoPan(u16);

impl StereoPan {
    /// Clamps a raw `0..=256` pan value into the valid stereo range.
    #[inline]
    pub(super) const fn clamped(raw: u16) -> Self {
        Self(if raw > 256 { 256 } else { raw })
    }

    /// Maps a virtual screen `x` coordinate (`0..VIRTUAL_WIDTH`) into stereo pan space.
    #[inline]
    pub(super) const fn from_virtual_x(x: i32) -> Self {
        let clamped_x = if x < 0 {
            0
        } else if x > VIRTUAL_WIDTH as i32 {
            VIRTUAL_WIDTH as i32
        } else {
            x
        };
        Self::clamped(((clamped_x * 256) / (VIRTUAL_WIDTH as i32)) as u16)
    }

    /// Pans a mono sample into a balanced `[left, right]` stereo pair.
    #[inline]
    pub(super) const fn apply(self, mono: i32) -> [i32; 2] {
        let right_gain = 96 + (self.0 >> 1) as i32;
        let left_gain = 224 - (self.0 >> 1) as i32;
        [(mono * left_gain) >> 8, (mono * right_gain) >> 8]
    }
}

/// Unclamped 32-bit stereo audio accumulator that clamps cleanly to `i16` PCM output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StereoSample(i32, i32);

impl StereoSample {
    #[inline]
    pub(super) const fn new(left: i32, right: i32) -> Self {
        Self(left, right)
    }

    #[inline]
    pub(super) const fn clamp_i16(self) -> [i16; 2] {
        [clamp_i16(self.0), clamp_i16(self.1)]
    }
}

#[inline]
const fn clamp_i16(v: i32) -> i16 {
    if v < i16::MIN as i32 {
        i16::MIN
    } else if v > i16::MAX as i32 {
        i16::MAX
    } else {
        v as i16
    }
}
