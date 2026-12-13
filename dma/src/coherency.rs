#![forbid(unsafe_code)]

use crate::types::{DmaAddress, DmaDirection, DmaFault};

/// Minimal 2-method contract governing CPU-cache maintenance across DMA ownership handoffs.
///
/// On hardware-coherent interconnects, [`CoherentCache`] provides a zero-cost no-op.
/// On non-coherent ARM boards, a platform-provided implementation executes:
/// - `DC CVAC` ([`CacheAction::Clean`]) before `ToDevice` / `Bidirectional` transfers,
/// - `DC CIVAC` ([`CacheAction::CleanAndInvalidate`]) before `FromDevice` transfers so no
///   stale dirty cache line can be evicted over incoming DMA writes,
/// - `DC IVAC` ([`CacheAction::Invalidate`]) after `FromDevice` / `Bidirectional` transfers
///   to discard speculative CPU prefetches.
pub trait CacheCoherency {
    /// Prepares a buffer range before handing ownership from CPU to hardware.
    fn prepare(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault>;

    /// Finalizes a buffer range after hardware completes a transfer.
    fn finish(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault>;
}

impl<M: CacheCoherency + ?Sized> CacheCoherency for &mut M {
    fn prepare(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        (**self).prepare(addr, len, direction)
    }

    fn finish(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        (**self).finish(addr, len, direction)
    }
}

/// Zero-cost [`CacheCoherency`] implementation for hardware cache-coherent DMA interconnects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoherentCache;

impl CoherentCache {
    /// Primary code-free constructor returning a hardware-coherent cache policy.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl CacheCoherency for CoherentCache {
    fn prepare(
        &mut self,
        addr: DmaAddress,
        len: usize,
        _direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        addr.verify_cache_line_aligned()?;
        if len == 0 {
            return Err(DmaFault::ZeroLength);
        }
        Ok(())
    }

    fn finish(
        &mut self,
        addr: DmaAddress,
        len: usize,
        _direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        addr.verify_cache_line_aligned()?;
        if len == 0 {
            return Err(DmaFault::ZeroLength);
        }
        Ok(())
    }
}

/// Cache maintenance action required by a DMA ownership transition on non-coherent interconnects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheAction {
    /// Clean dirty CPU cache lines to point of coherency (`DC CVAC`) prior to device read.
    Clean,
    /// Clean and invalidate CPU cache lines (`DC CIVAC`) prior to device write so no dirty
    /// line can be evicted over incoming DMA data.
    CleanAndInvalidate,
    /// Invalidate CPU cache lines (`DC IVAC`) after device write to discard speculative prefetches.
    Invalidate,
}

impl CacheAction {
    /// Returns the non-coherent cache maintenance action required before submitting `direction`.
    #[must_use]
    pub const fn for_prepare(direction: DmaDirection) -> Option<Self> {
        match direction {
            DmaDirection::ToDevice | DmaDirection::Bidirectional => Some(Self::Clean),
            DmaDirection::FromDevice => Some(Self::CleanAndInvalidate),
        }
    }

    /// Returns the non-coherent cache maintenance action required after completing `direction`.
    #[must_use]
    pub const fn for_finish(direction: DmaDirection) -> Option<Self> {
        match direction {
            DmaDirection::ToDevice => None,
            DmaDirection::FromDevice | DmaDirection::Bidirectional => Some(Self::Invalidate),
        }
    }
}

/// Single cache maintenance operation observed by [`FakeCache`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CacheEvent {
    action: CacheAction,
    addr: DmaAddress,
    len: usize,
}

impl CacheEvent {
    /// Primary code-free constructor pairing `action`, `addr`, and `len`.
    #[must_use]
    pub const fn new(action: CacheAction, addr: DmaAddress, len: usize) -> Self {
        Self { action, addr, len }
    }

    /// Returns the [`CacheAction`] executed.
    #[must_use]
    pub const fn action(self) -> CacheAction {
        self.action
    }

    /// Returns the base [`DmaAddress`] maintained.
    #[must_use]
    pub const fn addr(self) -> DmaAddress {
        self.addr
    }

    /// Returns the length in bytes maintained.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len
    }

    /// Returns `true` when `len == 0`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

/// Deterministic, fail-fast fake [`CacheCoherency`] recording non-coherent cache operations in fixed memory.
pub struct FakeCache<const N: usize> {
    events: [Option<CacheEvent>; N],
    len: usize,
    fail_next: bool,
}

impl<const N: usize> FakeCache<N> {
    /// Primary code-free constructor creating an empty cache-maintenance recorder.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            events: [None; N],
            len: 0,
            fail_next: false,
        }
    }

    /// Arms a one-shot [`DmaFault::CacheMaintenanceFailed`] injection for the next call.
    pub fn inject_failure(&mut self) {
        self.fail_next = true;
    }

    /// Returns the number of recorded [`CacheEvent`]s.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no cache maintenance events have been recorded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the `index`-th recorded [`CacheEvent`], if present.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<CacheEvent> {
        if index < self.len {
            self.events[index]
        } else {
            None
        }
    }

    fn push(&mut self, event: CacheEvent) {
        assert!(
            self.len < N,
            "FakeCache capacity ({N}) overflowed while recording cache event"
        );
        self.events[self.len] = Some(event);
        self.len += 1;
    }
}

impl<const N: usize> Default for FakeCache<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CacheCoherency for FakeCache<N> {
    fn prepare(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        if self.fail_next {
            self.fail_next = false;
            return Err(DmaFault::CacheMaintenanceFailed);
        }
        addr.verify_cache_line_aligned()?;
        if len == 0 {
            return Err(DmaFault::ZeroLength);
        }
        if let Some(action) = CacheAction::for_prepare(direction) {
            self.push(CacheEvent::new(action, addr, len));
        }
        Ok(())
    }

    fn finish(
        &mut self,
        addr: DmaAddress,
        len: usize,
        direction: DmaDirection,
    ) -> Result<(), DmaFault> {
        if self.fail_next {
            self.fail_next = false;
            return Err(DmaFault::CacheMaintenanceFailed);
        }
        addr.verify_cache_line_aligned()?;
        if len == 0 {
            return Err(DmaFault::ZeroLength);
        }
        if let Some(action) = CacheAction::for_finish(direction) {
            self.push(CacheEvent::new(action, addr, len));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_cache_records_non_coherent_arm_actions_for_all_directions() {
        let mut cache = FakeCache::<8>::new();
        let addr = DmaAddress::new(0x8000_0000);

        // ToDevice: Clean before submit, nothing on finish
        cache.prepare(addr, 128, DmaDirection::ToDevice).unwrap();
        cache.finish(addr, 128, DmaDirection::ToDevice).unwrap();
        assert_eq!(cache.len(), 1);
        assert_eq!(
            cache.get(0),
            Some(CacheEvent::new(CacheAction::Clean, addr, 128))
        );

        // FromDevice: CleanAndInvalidate before submit, Invalidate on finish
        cache.prepare(addr, 64, DmaDirection::FromDevice).unwrap();
        cache.finish(addr, 64, DmaDirection::FromDevice).unwrap();
        assert_eq!(cache.len(), 3);
        assert_eq!(
            cache.get(1),
            Some(CacheEvent::new(CacheAction::CleanAndInvalidate, addr, 64))
        );
        assert_eq!(
            cache.get(2),
            Some(CacheEvent::new(CacheAction::Invalidate, addr, 64))
        );

        // Bidirectional: Clean before submit, Invalidate on finish
        cache
            .prepare(addr, 256, DmaDirection::Bidirectional)
            .unwrap();
        cache
            .finish(addr, 256, DmaDirection::Bidirectional)
            .unwrap();
        assert_eq!(cache.len(), 5);
        assert_eq!(
            cache.get(3),
            Some(CacheEvent::new(CacheAction::Clean, addr, 256))
        );
        assert_eq!(
            cache.get(4),
            Some(CacheEvent::new(CacheAction::Invalidate, addr, 256))
        );
    }

    #[test]
    #[should_panic(expected = "FakeCache capacity (1) overflowed")]
    fn fk_cache_fails_fast_when_event_capacity_overflows() {
        let mut cache = FakeCache::<1>::new();
        let addr = DmaAddress::new(0x8000_0000);
        cache.prepare(addr, 64, DmaDirection::ToDevice).unwrap();
        cache.prepare(addr, 64, DmaDirection::ToDevice).unwrap();
    }
}
