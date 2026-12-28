//! Hardware-blind PCM audio streaming contract (`#![no_std]`, zero-heap, dyn-compatible).
//!
//! Apps and services render stereo 16-bit signed linear PCM frames (`[left, right]`) at
//! [`AUDIO_SAMPLE_RATE_HZ`] (`48 kHz`) into caller-supplied slices `&mut [[i16; 2]]`, making
//! stereo channel alignment a compile-time invariant while decoupling sound generation completely
//! from Intel HDA, VirtIO-Sound, or I2S hardware drivers.

/// Canonical Badger OS PCM sample rate in Hertz (`48 kHz`, universally supported by Intel HDA
/// codecs and VirtIO-Sound).
pub const AUDIO_SAMPLE_RATE_HZ: u32 = 48_000;

/// Canonical channel count (`2` = stereo `[left, right]`).
pub const AUDIO_CHANNELS: usize = 2;

/// Narrow 1-method polymorphic PCM audio generator/mixer contract (dyn-compatible, zero-heap).
pub trait AudioSource {
    /// Renders stereo 16-bit signed PCM frames (`[left, right]`) at [`AUDIO_SAMPLE_RATE_HZ`] into
    /// `out`, overwriting every frame.
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]);
}

impl<S: AudioSource + ?Sized> AudioSource for &mut S {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        (**self).mix_stereo_i16(out);
    }
}

/// Zero-sized null [`AudioSource`] emitting pure digital silence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SilentAudio;

impl SilentAudio {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl AudioSource for SilentAudio {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        out.fill([0, 0]);
    }
}

/// Immutable clamped master output volume (`0..=100`, where `0` is silent and `100` is unity gain).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioVolume(u8);

impl AudioVolume {
    /// Muted (`0%`).
    pub const MUTED: Self = Self(0);
    /// Full unity gain (`100%`).
    pub const FULL: Self = Self(100);
    /// Comfortable default playback volume (`75%`).
    pub const DEFAULT: Self = Self(75);

    /// Clamps `percent` into `0..=100`.
    #[must_use]
    pub const fn clamped(percent: u8) -> Self {
        if percent > 100 {
            Self(100)
        } else {
            Self(percent)
        }
    }

    /// Volume percentage (`0..=100`).
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// Returns `true` when volume is zero (digital silence).
    #[must_use]
    pub const fn is_silent(self) -> bool {
        self.0 == 0
    }

    /// Increases volume by `delta` percentage points, clamping at `100%`.
    #[must_use]
    pub const fn step_up(self, delta: u8) -> Self {
        Self::clamped(self.0.saturating_add(delta))
    }

    /// Decreases volume by `delta` percentage points, clamping at `0%`.
    #[must_use]
    pub const fn step_down(self, delta: u8) -> Self {
        Self(self.0.saturating_sub(delta))
    }

    /// Scales a single signed 16-bit PCM sample without overflow or floating-point math.
    #[must_use]
    pub const fn scale_sample(self, sample: i16) -> i16 {
        ((sample as i32 * self.0 as i32) / 100) as i16
    }

    /// Scales one stereo PCM frame `[left, right]`.
    #[must_use]
    pub const fn scale_frame(self, frame: [i16; 2]) -> [i16; 2] {
        [self.scale_sample(frame[0]), self.scale_sample(frame[1])]
    }
}

impl Default for AudioVolume {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silent_audio_zeroes_frames_and_volume_clamps_cleanly() {
        let mut buf = [[1234i16, -5678i16]; 4];
        SilentAudio::new().mix_stereo_i16(&mut buf);
        assert_eq!(buf, [[0, 0]; 4]);

        assert_eq!(AudioVolume::clamped(150).percent(), 100);
        assert!(AudioVolume::MUTED.is_silent());
        assert!(!AudioVolume::DEFAULT.is_silent());
        assert_eq!(AudioVolume::MUTED.scale_sample(20_000), 0);
        assert_eq!(AudioVolume::FULL.scale_sample(-12_345), -12_345);
        assert_eq!(
            AudioVolume::clamped(50).scale_frame([10_000, -4_000]),
            [5_000, -2_000]
        );
    }
}
