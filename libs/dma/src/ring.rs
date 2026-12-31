#![forbid(unsafe_code)]

use core::fmt;
use core::mem;

use badger_abi::DmaHandle;

use crate::buffer::{DmaBuf, InFlightDma, PollOutcome, QuarantinedDma};
use crate::channel::DmaChannel;
use crate::storage::DmaStorage;
use crate::types::{DeviceResetProof, DmaDirection, DmaFault, DmaRange, DmaTicket};

/// Typed index referencing one slot inside a [`DmaRing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RingIndex {
    slot: usize,
}

impl RingIndex {
    /// Primary code-free constructor wrapping a zero-based slot index.
    #[must_use]
    pub const fn new(slot: usize) -> Self {
        Self { slot }
    }

    /// Returns the underlying zero-based slot index.
    #[must_use]
    pub const fn slot(self) -> usize {
        self.slot
    }
}

impl fmt::Display for RingIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ring_slot({})", self.slot)
    }
}

/// Immutable snapshot of slot states across a [`DmaRing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RingOccupancy {
    capacity: usize,
    ready: usize,
    in_flight: usize,
    quarantined: usize,
}

impl RingOccupancy {
    /// Primary code-free constructor capturing ring occupancy counts.
    #[must_use]
    pub const fn new(capacity: usize, ready: usize, in_flight: usize, quarantined: usize) -> Self {
        Self {
            capacity,
            ready,
            in_flight,
            quarantined,
        }
    }

    /// Total fixed slot capacity `N`.
    #[must_use]
    pub const fn capacity(self) -> usize {
        self.capacity
    }

    /// Number of slots currently holding CPU-owned `Ready` [`DmaBuf`]s.
    #[must_use]
    pub const fn ready(self) -> usize {
        self.ready
    }

    /// Number of slots currently holding hardware-owned [`InFlightDma`]s.
    #[must_use]
    pub const fn in_flight(self) -> usize {
        self.in_flight
    }

    /// Number of slots currently holding [`QuarantinedDma`]s awaiting device reset.
    #[must_use]
    pub const fn quarantined(self) -> usize {
        self.quarantined
    }

    /// Number of unoccupied `Empty` slots.
    #[must_use]
    pub const fn empty(self) -> usize {
        self.capacity - self.ready - self.in_flight - self.quarantined
    }
}

/// Cohesive error returned when inserting a [`DmaBuf`] into a [`DmaRing`] fails,
/// returning the unconsumed [`DmaBuf`] so linear ownership is preserved.
pub struct RingPushFault<B> {
    fault: DmaFault,
    buf: DmaBuf<B>,
}

impl<B> RingPushFault<B> {
    /// Primary code-free constructor pairing `fault` and the unconsumed `buf`.
    #[must_use]
    pub const fn new(fault: DmaFault, buf: DmaBuf<B>) -> Self {
        Self { fault, buf }
    }

    /// Returns the underlying [`DmaFault`].
    #[must_use]
    pub const fn fault(&self) -> DmaFault {
        self.fault
    }

    /// Reclaims the unconsumed [`DmaBuf`].
    #[must_use]
    pub fn into_buf(self) -> DmaBuf<B> {
        self.buf
    }
}

impl<B: DmaStorage> fmt::Debug for RingPushFault<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RingPushFault({}, {:?})", self.fault, self.buf)
    }
}

/// Outcome of polling a specific [`DmaRing`] slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotPoll {
    /// Slot remains `InFlight`.
    Pending,
    /// Slot completed and transitioned back to `Ready`.
    Completed {
        bytes_transferred: usize,
        direction: DmaDirection,
    },
}

/// Descriptor returned by [`DmaRing::poll_any`] when an in-flight slot completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletedSlot {
    index: RingIndex,
    bytes_transferred: usize,
    direction: DmaDirection,
}

impl CompletedSlot {
    /// Primary code-free constructor binding `index`, `bytes_transferred`, and `direction`.
    #[must_use]
    pub const fn new(index: RingIndex, bytes_transferred: usize, direction: DmaDirection) -> Self {
        Self {
            index,
            bytes_transferred,
            direction,
        }
    }

    /// Returns the [`RingIndex`] that transitioned back to `Ready`.
    #[must_use]
    pub const fn index(self) -> RingIndex {
        self.index
    }

    /// Returns the number of bytes reported transferred by hardware.
    #[must_use]
    pub const fn bytes_transferred(self) -> usize {
        self.bytes_transferred
    }

    /// Returns the completed [`DmaDirection`].
    #[must_use]
    pub const fn direction(self) -> DmaDirection {
        self.direction
    }
}

enum RingSlot<B> {
    Empty,
    Ready(DmaBuf<B>),
    InFlight(InFlightDma<B>),
    Quarantined(QuarantinedDma<B>),
}

impl<B> RingSlot<B> {
    fn take_ready(&mut self) -> Option<DmaBuf<B>> {
        if !matches!(self, Self::Ready(_)) {
            return None;
        }
        match mem::replace(self, Self::Empty) {
            Self::Ready(buf) => Some(buf),
            other => {
                *self = other;
                None
            }
        }
    }

    fn take_in_flight(&mut self) -> Option<InFlightDma<B>> {
        if !matches!(self, Self::InFlight(_)) {
            return None;
        }
        match mem::replace(self, Self::Empty) {
            Self::InFlight(in_flight) => Some(in_flight),
            other => {
                *self = other;
                None
            }
        }
    }

    fn take_quarantined(&mut self) -> Option<QuarantinedDma<B>> {
        if !matches!(self, Self::Quarantined(_)) {
            return None;
        }
        match mem::replace(self, Self::Empty) {
            Self::Quarantined(q) => Some(q),
            other => {
                *self = other;
                None
            }
        }
    }
}

/// Fixed-capacity, heap-free typestate DMA descriptor ring managing `N` buffers across
/// `Empty`, `Ready` ([`DmaBuf`]), `InFlight` ([`InFlightDma`]), and `Quarantined` ([`QuarantinedDma`]).
///
/// Enforces strict state-machine transitions in `#![forbid(unsafe_code)]` drivers: a slot can
/// never be double-submitted, accessed by the CPU while in flight, or reused after abort without
/// a matching [`DeviceResetProof`].
pub struct DmaRing<B, const N: usize> {
    dma: DmaHandle,
    slots: [RingSlot<B>; N],
    poll_cursor: usize,
}

impl<B, const N: usize> DmaRing<B, N> {
    /// Primary code-free constructor creating an empty `N`-slot typestate ring bound to `dma`.
    #[must_use]
    pub const fn new(dma: DmaHandle) -> Self {
        Self {
            dma,
            slots: [const { RingSlot::Empty }; N],
            poll_cursor: 0,
        }
    }

    /// Returns the [`DmaHandle`] associated with this ring.
    #[must_use]
    pub const fn dma_handle(&self) -> DmaHandle {
        self.dma
    }

    /// Returns a snapshot of slot states across this ring.
    #[must_use]
    pub fn occupancy(&self) -> RingOccupancy {
        let mut ready = 0;
        let mut in_flight = 0;
        let mut quarantined = 0;
        for slot in &self.slots {
            match slot {
                RingSlot::Empty => {}
                RingSlot::Ready(_) => ready += 1,
                RingSlot::InFlight(_) => in_flight += 1,
                RingSlot::Quarantined(_) => quarantined += 1,
            }
        }
        RingOccupancy::new(N, ready, in_flight, quarantined)
    }

    /// Inserts a CPU-owned [`DmaBuf`] into the first `Empty` slot.
    pub fn insert_ready(&mut self, buf: DmaBuf<B>) -> Result<RingIndex, RingPushFault<B>> {
        let Some(idx) = self
            .slots
            .iter()
            .position(|slot| matches!(slot, RingSlot::Empty))
        else {
            return Err(RingPushFault::new(DmaFault::RingFull, buf));
        };
        self.slots[idx] = RingSlot::Ready(buf);
        Ok(RingIndex::new(idx))
    }

    /// Places a CPU-owned [`DmaBuf`] into a specific `Empty` slot `index`.
    pub fn put_ready(&mut self, index: RingIndex, buf: DmaBuf<B>) -> Result<(), RingPushFault<B>> {
        let Some(slot) = self.slots.get_mut(index.slot()) else {
            return Err(RingPushFault::new(DmaFault::InvalidSlotIndex, buf));
        };
        if !matches!(slot, RingSlot::Empty) {
            return Err(RingPushFault::new(DmaFault::RingFull, buf));
        }
        *slot = RingSlot::Ready(buf);
        Ok(())
    }

    /// Removes and returns the first `Ready` [`DmaBuf`] along with its [`RingIndex`].
    #[must_use]
    pub fn take_ready(&mut self) -> Option<(RingIndex, DmaBuf<B>)> {
        for (idx, slot) in self.slots.iter_mut().enumerate() {
            if let Some(buf) = slot.take_ready() {
                return Some((RingIndex::new(idx), buf));
            }
        }
        None
    }

    /// Removes and returns the `Ready` [`DmaBuf`] stored at `index`, if present.
    #[must_use]
    pub fn take_slot(&mut self, index: RingIndex) -> Option<DmaBuf<B>> {
        self.slots.get_mut(index.slot())?.take_ready()
    }

    /// Polls a specific `InFlight` slot, transitioning it back to `Ready` on completion.
    pub fn poll_slot<C: DmaChannel>(
        &mut self,
        index: RingIndex,
        channel: &mut C,
    ) -> Result<SlotPoll, DmaFault> {
        let slot = self
            .slots
            .get_mut(index.slot())
            .ok_or(DmaFault::InvalidSlotIndex)?;
        let in_flight = slot.take_in_flight().ok_or(DmaFault::SlotNotInFlight)?;
        match in_flight.poll(channel) {
            PollOutcome::Pending(still) => {
                *slot = RingSlot::InFlight(still);
                Ok(SlotPoll::Pending)
            }
            PollOutcome::Completed(done) => {
                let (buf, bytes_transferred, direction) = done.into_parts();
                *slot = RingSlot::Ready(buf);
                Ok(SlotPoll::Completed {
                    bytes_transferred,
                    direction,
                })
            }
            PollOutcome::Faulted(err) => {
                let (fault, still) = err.into_parts();
                *slot = RingSlot::InFlight(still);
                Err(fault)
            }
        }
    }

    /// Scans `InFlight` slots in round-robin order and completes the next finished transfer.
    pub fn poll_any<C: DmaChannel>(
        &mut self,
        channel: &mut C,
    ) -> Result<Option<CompletedSlot>, DmaFault> {
        if N == 0 {
            return Ok(None);
        }
        for offset in 0..N {
            let idx = (self.poll_cursor + offset) % N;
            if matches!(self.slots[idx], RingSlot::InFlight(_)) {
                if let SlotPoll::Completed {
                    bytes_transferred,
                    direction,
                } = self.poll_slot(RingIndex::new(idx), channel)?
                {
                    self.poll_cursor = (idx + 1) % N;
                    return Ok(Some(CompletedSlot::new(
                        RingIndex::new(idx),
                        bytes_transferred,
                        direction,
                    )));
                }
            }
        }
        Ok(None)
    }

    /// Aborts all `InFlight` slots, transitioning each into `Quarantined`.
    ///
    /// Returns the number of slots moved into quarantine. If an abort fails on a slot,
    /// that slot remains `InFlight` and the [`DmaFault`] is propagated fail-fast.
    pub fn abort_all<C: DmaChannel>(&mut self, channel: &mut C) -> Result<usize, DmaFault> {
        let mut quarantined = 0;
        for slot in &mut self.slots {
            let Some(in_flight) = slot.take_in_flight() else {
                continue;
            };
            match in_flight.abort(channel) {
                Ok(q) => {
                    *slot = RingSlot::Quarantined(q);
                    quarantined += 1;
                }
                Err(err) => {
                    let (fault, still) = err.into_parts();
                    *slot = RingSlot::InFlight(still);
                    return Err(fault);
                }
            }
        }
        Ok(quarantined)
    }
}

impl<B: DmaStorage, const N: usize> DmaRing<B, N> {
    /// Transitions a `Ready` slot into `InFlight` atomically. On error, restores the `Ready` slot.
    pub fn submit_slot<C: DmaChannel>(
        &mut self,
        index: RingIndex,
        channel: &mut C,
        range: DmaRange,
        direction: DmaDirection,
    ) -> Result<DmaTicket, DmaFault> {
        let slot = self
            .slots
            .get_mut(index.slot())
            .ok_or(DmaFault::InvalidSlotIndex)?;
        let buf = slot.take_ready().ok_or(DmaFault::SlotNotReady)?;
        match buf.submit(channel, self.dma, range, direction) {
            Ok(in_flight) => {
                let ticket = in_flight.ticket();
                *slot = RingSlot::InFlight(in_flight);
                Ok(ticket)
            }
            Err(err) => {
                let (fault, recovered) = err.into_parts();
                *slot = RingSlot::Ready(recovered);
                Err(fault)
            }
        }
    }

    /// Scrubs and transitions all `Quarantined` slots matching `proof` back into `Ready`.
    pub fn reclaim_quarantined(&mut self, proof: &DeviceResetProof) -> usize {
        let mut reclaimed = 0;
        for slot in &mut self.slots {
            let Some(q) = slot.take_quarantined() else {
                continue;
            };
            match q.reclaim_after_reset(proof) {
                Ok(buf) => {
                    *slot = RingSlot::Ready(buf);
                    reclaimed += 1;
                }
                Err(still_quarantined) => {
                    *slot = RingSlot::Quarantined(still_quarantined);
                }
            }
        }
        reclaimed
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::{CapSlot, DmaHandle, ExclusivePage};

    use super::*;
    use crate::channel::{FakeDma, SafeDma};
    use crate::storage::CacheLineBuf;
    use crate::types::DmaAddress;

    fn make_buf(slot: u16, addr: u64) -> DmaBuf<CacheLineBuf<64>> {
        DmaBuf::new(
            CacheLineBuf::<64>::zeroed(),
            ExclusivePage::from_index(slot),
            DmaAddress::new(addr),
        )
    }

    #[test]
    fn dma_ring_orchestrates_ready_in_flight_completion_and_quarantine_reclamation() {
        let dma = DmaHandle::new(CapSlot::new(4));
        let mut ring = DmaRing::<CacheLineBuf<64>, 2>::new(dma);
        let mut channel = SafeDma::new(FakeDma::<4>::with_latency(1));

        let i0 = ring.insert_ready(make_buf(1, 0x4000_0000)).unwrap();
        let i1 = ring.insert_ready(make_buf(2, 0x4000_0040)).unwrap();
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 2, 0, 0));

        // Third insert fails with RingFull and returns the unconsumed DmaBuf:
        let push_err = ring.insert_ready(make_buf(3, 0x4000_0080)).unwrap_err();
        assert_eq!(push_err.fault(), DmaFault::RingFull);
        assert_eq!(push_err.into_buf().page_slot(), CapSlot::new(3));

        // Take slot 0, write payload, put back, and submit:
        let mut buf0 = ring.take_slot(i0).unwrap();
        let range0 = buf0.write_from(0, b"tx-frame-0").unwrap();
        ring.put_ready(i0, buf0).unwrap();
        let _t0 = ring
            .submit_slot(i0, &mut channel, range0, DmaDirection::ToDevice)
            .unwrap();
        let _t1 = ring
            .submit_slot(
                i1,
                &mut channel,
                DmaRange::full(64),
                DmaDirection::FromDevice,
            )
            .unwrap();
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 0, 2, 0));

        // Double-submit of InFlight slot rejected cleanly:
        assert_eq!(
            ring.submit_slot(i0, &mut channel, range0, DmaDirection::ToDevice),
            Err(DmaFault::SlotNotReady)
        );

        // First poll_any ticks both Pending; second poll_any completes slot 0:
        assert_eq!(ring.poll_any(&mut channel).unwrap(), None);
        let done0 = ring.poll_any(&mut channel).unwrap().unwrap();
        assert_eq!(done0.index(), i0);
        assert_eq!(done0.bytes_transferred(), 10);
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 1, 1, 0));

        // Abort remaining in-flight slot 1 -> Quarantined:
        assert_eq!(ring.abort_all(&mut channel).unwrap(), 1);
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 1, 0, 1));

        // Wrong reset proof leaves quarantine intact; matching proof scrubs & restores:
        let wrong = DeviceResetProof::new(DmaHandle::new(CapSlot::new(9)), 1);
        assert_eq!(ring.reclaim_quarantined(&wrong), 0);
        assert_eq!(ring.occupancy().quarantined(), 1);

        let right = DeviceResetProof::new(dma, 1);
        assert_eq!(ring.reclaim_quarantined(&right), 1);
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 2, 0, 0));
    }
}
