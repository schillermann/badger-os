use core::fmt;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{FrameAddress, PAGE_SIZE};

/// Contiguous span of 4 KiB physical memory frames `[base, base + count * 4096)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameSpan {
    base: FrameAddress,
    count: usize,
}

impl FrameSpan {
    /// Code-free constructor binding `base` and `count` frames.
    pub const fn new(base: FrameAddress, count: usize) -> Self {
        Self { base, count }
    }

    /// Returns the number of 4 KiB frames covered by this span.
    pub const fn count(self) -> usize {
        self.count
    }

    /// Returns `true` when `frame` falls within `[base, base + count * 4096)`.
    pub const fn contains(self, frame: FrameAddress) -> bool {
        self.offset_of(frame).is_some()
    }

    /// Returns the `index`-th [`FrameAddress`] within this span, if `index < count`.
    pub const fn frame_at(self, index: usize) -> Option<FrameAddress> {
        if index >= self.count {
            return None;
        }
        match (index as u64).checked_mul(PAGE_SIZE) {
            Some(byte_offset) => match self.base.raw().checked_add(byte_offset) {
                Some(addr) => FrameAddress::from_aligned(addr),
                None => None,
            },
            None => None,
        }
    }

    /// Returns the zero-based frame offset of `frame` inside this span, if contained.
    pub const fn offset_of(self, frame: FrameAddress) -> Option<usize> {
        if frame.raw() < self.base.raw() {
            return None;
        }
        let delta_frames = (frame.raw() - self.base.raw()) / PAGE_SIZE;
        if delta_frames < self.count as u64 {
            Some(delta_frames as usize)
        } else {
            None
        }
    }
}

impl fmt::Display for FrameSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let end = self
            .base
            .raw()
            .saturating_add((self.count as u64).saturating_mul(PAGE_SIZE));
        write!(
            f,
            "{:#010x}..{:#010x} ({} frames)",
            self.base.raw(),
            end,
            self.count
        )
    }
}

/// Failure reason returned by a [`FramePool`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameFault {
    /// Pool has no free physical frames remaining.
    Exhausted,
    /// Frame budget enforced by [`QuotaFramePool`] has been reached.
    QuotaExceeded,
    /// Released [`FrameAddress`] does not belong to this pool's managed span.
    OutOfBounds,
    /// Released [`FrameAddress`] is already free or held in quarantine.
    DoubleRelease,
    /// Frame belongs to a hardware/firmware carve-out guarded by [`ReservedFramePool`].
    ReservedFrame,
    /// [`QuarantinedFramePool`] hold buffer reached capacity before device reset.
    QuarantineFull,
}

/// Physical 4 KiB frame supply contract (*Elegant Objects* domain noun rather than `-er`).
///
/// Implementations ([`ContiguousFramePool`], [`FakeFramePool`]) compose cleanly with
/// zero-cost decorators ([`QuotaFramePool`], [`ReservedFramePool`],
/// [`QuarantinedFramePool`], [`TracedFramePool`]).
pub trait FramePool {
    /// Claims one unused 4 KiB [`FrameAddress`] from the pool.
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault>;

    /// Returns a previously claimed [`FrameAddress`] back to the pool.
    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault>;
}

impl<P: FramePool + ?Sized> FramePool for &mut P {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        (**self).acquire()
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        (**self).release(frame)
    }
}

/// Bitmap-backed `no_std` physical [`FramePool`] managing up to `WORDS * 64` contiguous frames.
///
/// Bit `0` denotes an unclaimed frame and bit `1` denotes a claimed frame, allowing a
/// 100% code-free `const fn` constructor suitable for `.bss` placement.
pub struct ContiguousFramePool<const WORDS: usize> {
    span: FrameSpan,
    occupied: [u64; WORDS],
    claimed: usize,
}

impl<const WORDS: usize> ContiguousFramePool<WORDS> {
    /// Code-free constructor binding `span` with all frames initially unclaimed.
    pub const fn new(span: FrameSpan) -> Self {
        Self {
            span,
            occupied: [0; WORDS],
            claimed: 0,
        }
    }

    /// Effective frame capacity bounded by both `span.count()` and `WORDS * 64`.
    pub const fn capacity(&self) -> usize {
        let bitmap_limit = WORDS.saturating_mul(64);
        if self.span.count() < bitmap_limit {
            self.span.count()
        } else {
            bitmap_limit
        }
    }

    /// Number of currently claimed frames.
    pub const fn claimed(&self) -> usize {
        self.claimed
    }

    /// Number of currently unclaimed frames available for [`FramePool::acquire`].
    pub const fn available(&self) -> usize {
        self.capacity().saturating_sub(self.claimed)
    }
}

impl<const WORDS: usize> FramePool for ContiguousFramePool<WORDS> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        let cap = self.capacity();
        let Some((word_idx, word)) = self
            .occupied
            .iter_mut()
            .enumerate()
            .find(|(_, w)| **w != u64::MAX)
        else {
            return Err(FrameFault::Exhausted);
        };

        let bit = word.trailing_ones() as usize;
        let index = word_idx * 64 + bit;
        if index >= cap {
            return Err(FrameFault::Exhausted);
        }

        let frame = self.span.frame_at(index).ok_or(FrameFault::Exhausted)?;
        *word |= 1_u64 << bit;
        self.claimed += 1;
        Ok(frame)
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        let index = self.span.offset_of(frame).ok_or(FrameFault::OutOfBounds)?;
        if index >= self.capacity() {
            return Err(FrameFault::OutOfBounds);
        }

        let mask = 1_u64 << (index % 64);
        let word = &mut self.occupied[index / 64];
        if *word & mask == 0 {
            return Err(FrameFault::DoubleRelease);
        }

        *word &= !mask;
        self.claimed -= 1;
        Ok(())
    }
}

/// Decorator enforcing an explicit frame-allocation ceiling around `origin`.
pub struct QuotaFramePool<P> {
    limit: usize,
    used: usize,
    origin: P,
}

impl<P> QuotaFramePool<P> {
    /// Primary code-free constructor binding `limit`, initial `used`, and `origin`.
    pub const fn with_usage(limit: usize, used: usize, origin: P) -> Self {
        Self {
            limit,
            used,
            origin,
        }
    }

    /// Secondary constructor starting with `0` frames used under `limit`.
    pub const fn new(limit: usize, origin: P) -> Self {
        Self::with_usage(limit, 0, origin)
    }

    /// Returns the number of frames currently charged against this quota.
    pub const fn used(&self) -> usize {
        self.used
    }

    /// Returns the remaining frame quota before [`FrameFault::QuotaExceeded`].
    pub const fn remaining(&self) -> usize {
        self.limit.saturating_sub(self.used)
    }
}

impl<P: FramePool> FramePool for QuotaFramePool<P> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        if self.used >= self.limit {
            return Err(FrameFault::QuotaExceeded);
        }
        let frame = self.origin.acquire()?;
        self.used += 1;
        Ok(frame)
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        if self.used == 0 {
            return Err(FrameFault::DoubleRelease);
        }
        self.origin.release(frame)?;
        self.used -= 1;
        Ok(())
    }
}

/// Decorator carving out a forbidden hardware/kernel [`FrameSpan`] from `origin`.
///
/// Any frame inside `reserved` yielded by `origin.acquire()` is permanently skipped,
/// and any attempt to `release` a frame inside `reserved` fails with [`FrameFault::ReservedFrame`].
pub struct ReservedFramePool<P> {
    reserved: FrameSpan,
    origin: P,
}

impl<P> ReservedFramePool<P> {
    /// Code-free constructor guarding `reserved` frames around `origin`.
    pub const fn new(reserved: FrameSpan, origin: P) -> Self {
        Self { reserved, origin }
    }
}

impl<P: FramePool> FramePool for ReservedFramePool<P> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        loop {
            let candidate = self.origin.acquire()?;
            if !self.reserved.contains(candidate) {
                return Ok(candidate);
            }
        }
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        if self.reserved.contains(frame) {
            return Err(FrameFault::ReservedFrame);
        }
        self.origin.release(frame)
    }
}

/// Fixed-capacity `no_std` buffer holding DMA-tainted frames out of general circulation.
struct QuarantineHold<const N: usize> {
    frames: [FrameAddress; N],
    len: usize,
}

impl<const N: usize> QuarantineHold<N> {
    const fn new() -> Self {
        Self {
            frames: [FrameAddress::from_frame_index(0); N],
            len: 0,
        }
    }

    fn active(&self) -> &[FrameAddress] {
        &self.frames[..self.len]
    }

    fn contains(&self, frame: FrameAddress) -> bool {
        self.active().contains(&frame)
    }

    fn insert(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        if self.contains(frame) {
            return Err(FrameFault::DoubleRelease);
        }
        if self.len >= N {
            return Err(FrameFault::QuarantineFull);
        }
        self.frames[self.len] = frame;
        self.len += 1;
        Ok(())
    }

    fn peek_last(&self) -> Option<FrameAddress> {
        if self.len == 0 {
            None
        } else {
            Some(self.frames[self.len - 1])
        }
    }

    fn discard_last(&mut self) {
        self.len -= 1;
    }
}

/// Decorator isolating DMA-active physical frames on driver crash (`docs/ARCHITECTURE.md` §6).
///
/// Quarantined frames remain withheld from `origin` so no other process can acquire them
/// while rogue peripheral DMA may still be in flight, until [`Self::reclaim_quarantined`]
/// is invoked after hardware device reset.
pub struct QuarantinedFramePool<P, const CAP: usize> {
    hold: QuarantineHold<CAP>,
    origin: P,
}

impl<P, const CAP: usize> QuarantinedFramePool<P, CAP> {
    /// Code-free constructor wrapping `origin` with an empty quarantine hold.
    pub const fn new(origin: P) -> Self {
        Self {
            hold: QuarantineHold::new(),
            origin,
        }
    }

    /// Places an in-flight DMA `frame` into quarantine rather than releasing it to `origin`.
    pub fn quarantine(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        self.hold.insert(frame)
    }

    /// Number of physical frames currently isolated in quarantine.
    pub const fn quarantined_count(&self) -> usize {
        self.hold.len
    }
}

impl<P: FramePool, const CAP: usize> QuarantinedFramePool<P, CAP> {
    /// Releases all quarantined frames back into `origin` once hardware DMA has been reset.
    pub fn reclaim_quarantined(&mut self) -> Result<usize, FrameFault> {
        let mut reclaimed = 0;
        while let Some(frame) = self.hold.peek_last() {
            self.origin.release(frame)?;
            self.hold.discard_last();
            reclaimed += 1;
        }
        Ok(reclaimed)
    }
}

impl<P: FramePool, const CAP: usize> FramePool for QuarantinedFramePool<P, CAP> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        self.origin.acquire()
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        if self.hold.contains(frame) {
            return Err(FrameFault::DoubleRelease);
        }
        self.origin.release(frame)
    }
}

/// Diagnostic [`FramePool`] decorator logging `acquire` and `release` events onto `console`.
pub struct TracedFramePool<P, C> {
    origin: P,
    console: C,
}

impl<P, C> TracedFramePool<P, C> {
    /// Code-free constructor wrapping `origin` with `[FRAME]` diagnostics onto `console`.
    pub const fn new(origin: P, console: C) -> Self {
        Self { origin, console }
    }
}

impl<P: FramePool, C: Console> FramePool for TracedFramePool<P, C> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        let outcome = self.origin.acquire();
        match outcome {
            Ok(frame) => Scribe::new(TaggedConsole::new(&mut self.console, "[FRAME] "))
                .inscribe_line(format_args!("acquire -> Ok({:#x})", frame.raw())),
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[FRAME] "))
                .inscribe_line(format_args!("acquire -> Err({fault:?})")),
        }
        outcome
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        let outcome = self.origin.release(frame);
        Scribe::new(TaggedConsole::new(&mut self.console, "[FRAME] "))
            .inscribe_line(format_args!("release({:#x}) -> {outcome:?}", frame.raw()));
        outcome
    }
}

/// Entry tracked inside [`FakeFramePool`].
#[derive(Clone, Copy)]
struct FakeFrameSlot {
    frame: FrameAddress,
    claimed: bool,
}

/// First-class fake [`FramePool`] (`FakeFramePool`) for deterministic `no_std` unit tests.
pub struct FakeFramePool<const CAP: usize> {
    slots: [FakeFrameSlot; CAP],
    seeded: usize,
}

impl<const CAP: usize> FakeFramePool<CAP> {
    /// Code-free constructor creating an empty fake pool with capacity `CAP`.
    pub const fn new() -> Self {
        Self {
            slots: [FakeFrameSlot {
                frame: FrameAddress::from_frame_index(0),
                claimed: false,
            }; CAP],
            seeded: 0,
        }
    }

    /// Registers all frames in `span` into the fake pool (failing fast on overflow/duplicate).
    pub fn seed_span(&mut self, span: FrameSpan) {
        assert!(
            self.seeded.saturating_add(span.count()) <= CAP,
            "FakeFramePool capacity exhausted by seeded FrameSpan"
        );
        for idx in 0..span.count() {
            self.seed(span.frame_at(idx).expect("valid frame offset"));
        }
    }

    /// Registers an unclaimed [`FrameAddress`] into the fake pool (failing fast on overflow/duplicate).
    pub fn seed(&mut self, frame: FrameAddress) {
        assert!(self.seeded < CAP, "FakeFramePool seed capacity exhausted");
        assert!(
            !self.slots[..self.seeded].iter().any(|s| s.frame == frame),
            "duplicate frame seeded into FakeFramePool"
        );
        self.slots[self.seeded] = FakeFrameSlot {
            frame,
            claimed: false,
        };
        self.seeded += 1;
    }

    /// Returns the count of unclaimed seeded frames.
    pub fn available(&self) -> usize {
        self.slots[..self.seeded]
            .iter()
            .filter(|slot| !slot.claimed)
            .count()
    }
}

impl<const CAP: usize> Default for FakeFramePool<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> FramePool for FakeFramePool<CAP> {
    fn acquire(&mut self) -> Result<FrameAddress, FrameFault> {
        let slot = self.slots[..self.seeded]
            .iter_mut()
            .find(|slot| !slot.claimed)
            .ok_or(FrameFault::Exhausted)?;
        slot.claimed = true;
        Ok(slot.frame)
    }

    fn release(&mut self, frame: FrameAddress) -> Result<(), FrameFault> {
        let slot = self.slots[..self.seeded]
            .iter_mut()
            .find(|slot| slot.frame == frame)
            .ok_or(FrameFault::OutOfBounds)?;
        if !slot.claimed {
            return Err(FrameFault::DoubleRelease);
        }
        slot.claimed = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;

    #[test]
    fn contiguous_frame_pool_acquires_releases_and_rejects_double_release() {
        let base = FrameAddress::from_aligned(0x4000_0000).unwrap();
        let mut pool = ContiguousFramePool::<2>::new(FrameSpan::new(base, 66));
        assert_eq!(pool.capacity(), 66);
        assert_eq!(pool.available(), 66);

        let first = pool.acquire().unwrap();
        let second = pool.acquire().unwrap();
        assert_eq!(first.raw(), 0x4000_0000);
        assert_eq!(second.raw(), 0x4000_1000);
        assert_eq!(pool.claimed(), 2);
        assert_eq!(pool.available(), 64);

        pool.release(first).unwrap();
        assert_eq!(pool.release(first), Err(FrameFault::DoubleRelease));
        assert_eq!(
            pool.release(FrameAddress::from_aligned(0x1000_0000).unwrap()),
            Err(FrameFault::OutOfBounds)
        );

        // Freed lowest slot is deterministically recycled next:
        assert_eq!(pool.acquire().unwrap(), first);
    }

    #[test]
    fn composed_quota_reserved_quarantined_and_traced_decorators_enforce_policies() {
        let base = FrameAddress::from_aligned(0x8000_0000).unwrap();
        let raw = ContiguousFramePool::<1>::new(FrameSpan::new(base, 8));
        // Reserve first 2 frames (0x8000_0000 and 0x8000_1000) for kernel image:
        let reserved = FrameSpan::new(base, 2);
        let mut log = FakeConsole::<512>::new();

        let mut traced = TracedFramePool::new(raw, &mut log);
        let mut reserved_pool = ReservedFramePool::new(reserved, &mut traced as &mut dyn FramePool);
        let mut quota = QuotaFramePool::new(2, &mut reserved_pool as &mut dyn FramePool);
        let mut pool = QuarantinedFramePool::<_, 4>::new(&mut quota as &mut dyn FramePool);

        // Skips reserved 0x8000_0000 & 0x8000_1000 transparently:
        let f0 = pool.acquire().unwrap();
        let f1 = pool.acquire().unwrap();
        assert_eq!(f0.raw(), 0x8000_2000);
        assert_eq!(f1.raw(), 0x8000_3000);

        // Quota of 2 frames reached:
        assert_eq!(pool.acquire(), Err(FrameFault::QuotaExceeded));

        // Quarantining f0 on simulated DMA driver crash withholds it from origin & quota:
        pool.quarantine(f0).unwrap();
        assert_eq!(pool.quarantined_count(), 1);
        assert_eq!(pool.release(f0), Err(FrameFault::DoubleRelease));
        assert_eq!(pool.acquire(), Err(FrameFault::QuotaExceeded));

        // After device reset, quarantined frames return to origin and free quota:
        assert_eq!(pool.reclaim_quarantined().unwrap(), 1);
        assert_eq!(pool.quarantined_count(), 0);
        assert_eq!(pool.acquire().unwrap(), f0);

        // Releasing a reserved kernel frame directly is rejected:
        assert_eq!(pool.release(base), Err(FrameFault::ReservedFrame));

        let rendered = log.text().unwrap();
        assert!(rendered.contains("[FRAME] acquire -> Ok(0x80002000)\n"));
        assert!(rendered.contains("[FRAME] release(0x80002000) -> Ok(())\n"));
    }
}
