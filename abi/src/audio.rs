//! Hardware-blind PCM audio streaming contract (`#![no_std]`, zero-heap, dyn-compatible).
//!
//! Apps and services render stereo 16-bit signed linear PCM frames (`[left, right]`) at
//! [`AUDIO_SAMPLE_RATE_HZ`] (`48 kHz`) into caller-supplied slices `&mut [[i16; 2]]`, making
//! stereo channel alignment a compile-time invariant while decoupling sound generation completely
//! from Intel HDA, VirtIO-Sound, or I2S hardware drivers.

use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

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

/// Stack chunk size (`64` stereo frames = `256 B`) used when topping up [`PcmRingBuffer`].
const PCM_RING_PUSH_CHUNK: usize = 64;

/// Packed stereo 16-bit PCM frame (`[left, right]` in one `u32`) for lock-free atomic storage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StereoSample(u32);

impl StereoSample {
    const fn from_frame([left, right]: [i16; 2]) -> Self {
        Self((left as u16 as u32) | ((right as u16 as u32) << 16))
    }

    const fn to_frame(self) -> [i16; 2] {
        [
            (self.0 & 0xffff) as u16 as i16,
            (self.0 >> 16) as u16 as i16,
        ]
    }
}

/// Lock-free single-producer / single-consumer (SPSC) stereo PCM ring buffer (`#![no_std]`,
/// `#![forbid(unsafe_code)]`, zero-heap).
///
/// Decouples cooperative game/app synthesis (producer) from real-time hardware DMA interrupts or
/// audio output services (consumer) by packing each stereo frame into one [`AtomicU32`] and
/// synchronizing `write_pos` / `read_pos` with `Acquire`/`Release` ordering.
/// Maximum buffered capacity is `N - 1` frames (`N >= 2`).
pub struct PcmRingBuffer<const N: usize> {
    frames: [AtomicU32; N],
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
}

impl<const N: usize> PcmRingBuffer<N> {
    /// Creates an empty ring buffer (usable in `static` items).
    #[must_use]
    pub const fn new() -> Self {
        Self {
            frames: [const { AtomicU32::new(0) }; N],
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
        }
    }

    const fn distance(write: usize, read: usize) -> usize {
        (write + N - read) % N
    }

    const fn next_slot(idx: usize) -> usize {
        let next = idx + 1;
        if next == N {
            0
        } else {
            next
        }
    }

    /// Number of stereo frames currently queued for playback.
    #[must_use]
    pub fn buffered_frames(&self) -> usize {
        if N < 2 {
            return 0;
        }
        Self::distance(
            self.write_pos.load(Ordering::Acquire),
            self.read_pos.load(Ordering::Acquire),
        )
    }

    /// Producer-side helper: pulls stereo PCM frames from `source` until at least
    /// `target_lead_frames` (clamped to `N - 1`) are queued in the ring, returning the number of
    /// frames pushed.
    pub fn push_from_source(
        &self,
        source: &mut dyn AudioSource,
        target_lead_frames: usize,
    ) -> usize {
        if N < 2 {
            return 0;
        }
        let goal = target_lead_frames.min(N - 1);
        let mut write = self.write_pos.load(Ordering::Relaxed);
        let buffered = Self::distance(write, self.read_pos.load(Ordering::Acquire));
        if buffered >= goal {
            return 0;
        }

        let mut remaining = goal - buffered;
        let mut pushed = 0usize;
        let mut chunk = [[0i16; 2]; PCM_RING_PUSH_CHUNK];

        while remaining > 0 {
            let take = remaining.min(PCM_RING_PUSH_CHUNK);
            source.mix_stereo_i16(&mut chunk[..take]);
            for &frame in &chunk[..take] {
                self.frames[write].store(StereoSample::from_frame(frame).0, Ordering::Relaxed);
                write = Self::next_slot(write);
            }
            self.write_pos.store(write, Ordering::Release);
            remaining -= take;
            pushed += take;
        }

        pushed
    }

    /// Returns a consumer view implementing [`AudioSource`] that drains queued frames and emits
    /// clean digital silence `[0, 0]` on underrun (never replaying stale audio).
    #[must_use]
    pub const fn reader(&self) -> PcmRingReader<'_, N> {
        PcmRingReader { ring: self }
    }
}

impl<const N: usize> Default for PcmRingBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Consumer-side [`AudioSource`] adapter draining frames from a [`PcmRingBuffer`].
pub struct PcmRingReader<'a, const N: usize> {
    ring: &'a PcmRingBuffer<N>,
}

impl<const N: usize> AudioSource for PcmRingReader<'_, N> {
    fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
        if N < 2 {
            out.fill([0, 0]);
            return;
        }
        let mut read = self.ring.read_pos.load(Ordering::Relaxed);
        let available =
            PcmRingBuffer::<N>::distance(self.ring.write_pos.load(Ordering::Acquire), read);
        let take = available.min(out.len());

        for frame in out.iter_mut().take(take) {
            *frame = StereoSample(self.ring.frames[read].load(Ordering::Relaxed)).to_frame();
            read = PcmRingBuffer::<N>::next_slot(read);
        }
        if take > 0 {
            self.ring.read_pos.store(read, Ordering::Release);
        }
        if take < out.len() {
            out[take..].fill([0, 0]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RampSource(i16);

    impl AudioSource for RampSource {
        fn mix_stereo_i16(&mut self, out: &mut [[i16; 2]]) {
            for frame in out.iter_mut() {
                let l = self.0;
                let r = l.wrapping_neg();
                *frame = [l, r];
                self.0 = self.0.wrapping_add(1);
            }
        }
    }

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

    #[test]
    fn pcm_ring_buffer_preserves_stereo_wrap_around_and_zeroes_underrun() {
        let ring: PcmRingBuffer<16> = PcmRingBuffer::new();
        let mut src = RampSource(-3);

        // Target lead above N-1 clamps cleanly to 15 frames.
        assert_eq!(ring.push_from_source(&mut src, 32), 15);
        assert_eq!(ring.buffered_frames(), 15);
        assert_eq!(ring.push_from_source(&mut src, 15), 0);

        let mut out = [[0i16; 2]; 10];
        ring.reader().mix_stereo_i16(&mut out);
        assert_eq!(out[0], [-3, 3]);
        assert_eq!(out[3], [0, 0]);
        assert_eq!(out[9], [6, -6]);
        assert_eq!(ring.buffered_frames(), 5);

        // Top up across the ring wrap boundary and drain more than buffered to verify silence tail.
        assert_eq!(ring.push_from_source(&mut src, 12), 7);
        assert_eq!(ring.buffered_frames(), 12);

        let mut drain = [[99i16; 2]; 16];
        ring.reader().mix_stereo_i16(&mut drain);
        assert_eq!(drain[0], [7, -7]);
        assert_eq!(drain[11], [18, -18]);
        assert_eq!(drain[12..], [[0, 0]; 4]);
        assert_eq!(ring.buffered_frames(), 0);
    }
}
