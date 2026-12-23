#![forbid(unsafe_code)]

use crate::coherency::CacheCoherency;
use crate::types::{DmaAddress, DmaDirection, DmaFault, DmaRequest, DmaTicket, TransferProgress};

/// Minimal 3-method contract for submitting, polling, and aborting hardware DMA transfers.
///
/// Concrete adapters translate these intents into `DmaCap` syscalls or verified bus-master
/// descriptor ring writes, while Elegant Objects decorators compose validation, sealing,
/// concurrency caps, cache coherency, metrics, and tracing.
pub trait DmaChannel {
    /// Submits a validated [`DmaRequest`] and returns an opaque [`DmaTicket`].
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault>;

    /// Polls hardware progress for an active [`DmaTicket`].
    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault>;

    /// Aborts an active [`DmaTicket`], transitioning its backing buffer toward quarantine.
    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault>;
}

impl<C: DmaChannel + ?Sized> DmaChannel for &mut C {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        (**self).submit(request)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        (**self).poll(ticket)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        (**self).abort(ticket)
    }
}

/// Decorator enforcing non-null cache-line alignment, non-zero length, and overflow-free
/// bus addresses before delegating `submit` to `inner`.
pub struct ValidatedDma<C> {
    inner: C,
}

impl<C> ValidatedDma<C> {
    /// Primary code-free constructor wrapping `inner`.
    #[must_use]
    pub const fn new(inner: C) -> Self {
        Self { inner }
    }

    /// Borrows the wrapped [`DmaChannel`] immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Borrows the wrapped [`DmaChannel`] mutably.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.inner
    }

    /// Unwraps and returns the inner [`DmaChannel`].
    #[must_use]
    pub fn into_inner(self) -> C {
        self.inner
    }
}

impl<C: DmaChannel> DmaChannel for ValidatedDma<C> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        request.bus_addr().verify_cache_line_aligned()?;
        if request.range().is_empty() {
            return Err(DmaFault::ZeroLength);
        }
        let start = request.transfer_address()?;
        let _end = start.checked_add(request.range().len())?;
        self.inner.submit(request)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        self.inner.poll(ticket)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        self.inner.abort(ticket)
    }
}

/// Decorator supporting irreversible channel sealing (e.g. on fault or driver teardown).
///
/// Once [`seal`](Self::seal) is called, new `submit` requests fail fast with
/// [`DmaFault::ChannelSealed`], while `poll` and `abort` continue delegating so existing
/// in-flight buffers can be cleanly drained or quarantined.
pub struct SealedDma<C> {
    inner: C,
    sealed: bool,
}

impl<C> SealedDma<C> {
    /// Primary code-free constructor wrapping `inner` in an initially open state.
    #[must_use]
    pub const fn new(inner: C) -> Self {
        Self {
            inner,
            sealed: false,
        }
    }

    /// Irreversibly seals this channel against all future `submit` calls.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Returns `true` once [`seal`](Self::seal) has been invoked.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.sealed
    }

    /// Borrows the wrapped [`DmaChannel`] immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Borrows the wrapped [`DmaChannel`] mutably.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.inner
    }

    /// Unwraps and returns the inner [`DmaChannel`].
    #[must_use]
    pub fn into_inner(self) -> C {
        self.inner
    }
}

impl<C: DmaChannel> DmaChannel for SealedDma<C> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if self.sealed {
            return Err(DmaFault::ChannelSealed);
        }
        self.inner.submit(request)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        self.inner.poll(ticket)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        self.inner.abort(ticket)
    }
}

/// Decorator bounding both concurrent in-flight transfers and total lifetime submissions.
pub struct CappedDma<C> {
    inner: C,
    max_in_flight: usize,
    in_flight: usize,
    remaining_submissions: usize,
}

impl<C> CappedDma<C> {
    /// Primary code-free constructor bounding concurrent `max_in_flight` and lifetime `budget`.
    #[must_use]
    pub const fn new(inner: C, max_in_flight: usize, budget: usize) -> Self {
        Self {
            inner,
            max_in_flight,
            in_flight: 0,
            remaining_submissions: budget,
        }
    }

    /// Returns the current number of active in-flight transfers tracked by this decorator.
    #[must_use]
    pub const fn in_flight(&self) -> usize {
        self.in_flight
    }

    /// Returns the remaining lifetime submission budget.
    #[must_use]
    pub const fn remaining_submissions(&self) -> usize {
        self.remaining_submissions
    }

    /// Borrows the wrapped [`DmaChannel`] immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Unwraps and returns the inner [`DmaChannel`].
    #[must_use]
    pub fn into_inner(self) -> C {
        self.inner
    }
}

impl<C: DmaChannel> DmaChannel for CappedDma<C> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if self.in_flight >= self.max_in_flight {
            return Err(DmaFault::InFlightLimitReached);
        }
        if self.remaining_submissions == 0 {
            return Err(DmaFault::SubmissionBudgetExhausted);
        }
        let ticket = self.inner.submit(request)?;
        self.in_flight += 1;
        self.remaining_submissions -= 1;
        Ok(ticket)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        let progress = self.inner.poll(ticket)?;
        if matches!(progress, TransferProgress::Completed { .. }) {
            self.in_flight = self.in_flight.saturating_sub(1);
        }
        Ok(progress)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        self.inner.abort(ticket)?;
        self.in_flight = self.in_flight.saturating_sub(1);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
struct TrackedTransfer {
    ticket: DmaTicket,
    addr: DmaAddress,
    len: usize,
    direction: DmaDirection,
}

/// Decorator pairing a [`DmaChannel`] with a [`CacheCoherency`] policy so cache clean
/// executes before `submit` and cache invalidate executes upon `Completed`.
pub struct CoherentDma<C, M, const N: usize> {
    inner: C,
    cache: M,
    tracked: [Option<TrackedTransfer>; N],
}

impl<C, M, const N: usize> CoherentDma<C, M, N> {
    /// Primary code-free constructor pairing `inner` with cache policy `cache`.
    #[must_use]
    pub const fn new(inner: C, cache: M) -> Self {
        Self {
            inner,
            cache,
            tracked: [None; N],
        }
    }

    /// Borrows the wrapped [`CacheCoherency`] policy immutably.
    #[must_use]
    pub const fn cache(&self) -> &M {
        &self.cache
    }

    /// Borrows the wrapped [`DmaChannel`] immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Unwraps and returns `(inner, cache)`.
    #[must_use]
    pub fn into_parts(self) -> (C, M) {
        (self.inner, self.cache)
    }

    fn find_free_slot(&self) -> Option<usize> {
        self.tracked.iter().position(Option::is_none)
    }

    fn find_ticket(&self, ticket: DmaTicket) -> Option<usize> {
        self.tracked
            .iter()
            .position(|slot| matches!(slot, Some(entry) if entry.ticket == ticket))
    }
}

impl<C: DmaChannel, M: CacheCoherency, const N: usize> DmaChannel for CoherentDma<C, M, N> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if request.range().is_empty() {
            return Err(DmaFault::ZeroLength);
        }
        let Some(slot_idx) = self.find_free_slot() else {
            return Err(DmaFault::InFlightLimitReached);
        };
        let base_addr = request.bus_addr();
        let total_len = request
            .range()
            .offset()
            .checked_add(request.range().len())
            .ok_or(DmaFault::AddressOverflow)?;
        self.cache
            .prepare(base_addr, total_len, request.direction())?;
        let ticket = self.inner.submit(request)?;
        self.tracked[slot_idx] = Some(TrackedTransfer {
            ticket,
            addr: base_addr,
            len: total_len,
            direction: request.direction(),
        });
        Ok(ticket)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        let progress = self.inner.poll(ticket)?;
        if matches!(progress, TransferProgress::Completed { .. }) {
            if let Some(idx) = self.find_ticket(ticket) {
                if let Some(entry) = self.tracked[idx].take() {
                    self.cache.finish(entry.addr, entry.len, entry.direction)?;
                }
            }
        }
        Ok(progress)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        self.inner.abort(ticket)?;
        if let Some(idx) = self.find_ticket(ticket) {
            self.tracked[idx] = None;
        }
        Ok(())
    }
}

/// Immutable counters snapshot captured by [`CountedDma`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaStats {
    submitted: u64,
    completed: u64,
    aborted: u64,
    rejected: u64,
    bytes_transferred: u64,
}

impl DmaStats {
    /// Primary code-free constructor initializing zeroed counters.
    #[must_use]
    pub const fn zeroed() -> Self {
        Self {
            submitted: 0,
            completed: 0,
            aborted: 0,
            rejected: 0,
            bytes_transferred: 0,
        }
    }

    /// Total successful `submit` calls.
    #[must_use]
    pub const fn submitted(self) -> u64 {
        self.submitted
    }

    /// Total `poll` calls that observed `Completed`.
    #[must_use]
    pub const fn completed(self) -> u64 {
        self.completed
    }

    /// Total successful `abort` calls.
    #[must_use]
    pub const fn aborted(self) -> u64 {
        self.aborted
    }

    /// Total rejected `submit`, `poll`, or `abort` calls.
    #[must_use]
    pub const fn rejected(self) -> u64 {
        self.rejected
    }

    /// Cumulative bytes reported by completed transfers.
    #[must_use]
    pub const fn bytes_transferred(self) -> u64 {
        self.bytes_transferred
    }
}

/// Decorator accounting submitted, completed, aborted, and rejected DMA operations.
pub struct CountedDma<C> {
    inner: C,
    stats: DmaStats,
}

impl<C> CountedDma<C> {
    /// Primary code-free constructor wrapping `inner` with zeroed metrics.
    #[must_use]
    pub const fn new(inner: C) -> Self {
        Self {
            inner,
            stats: DmaStats::zeroed(),
        }
    }

    /// Returns a snapshot of the accumulated [`DmaStats`].
    #[must_use]
    pub const fn stats(&self) -> DmaStats {
        self.stats
    }

    /// Borrows the wrapped [`DmaChannel`] immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.inner
    }

    /// Unwraps and returns the inner [`DmaChannel`].
    #[must_use]
    pub fn into_inner(self) -> C {
        self.inner
    }
}

impl<C: DmaChannel> DmaChannel for CountedDma<C> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        match self.inner.submit(request) {
            Ok(ticket) => {
                self.stats.submitted += 1;
                Ok(ticket)
            }
            Err(fault) => {
                self.stats.rejected += 1;
                Err(fault)
            }
        }
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        match self.inner.poll(ticket) {
            Ok(progress) => {
                if let TransferProgress::Completed { bytes_transferred } = progress {
                    self.stats.completed += 1;
                    self.stats.bytes_transferred += bytes_transferred as u64;
                }
                Ok(progress)
            }
            Err(fault) => {
                self.stats.rejected += 1;
                Err(fault)
            }
        }
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        match self.inner.abort(ticket) {
            Ok(()) => {
                self.stats.aborted += 1;
                Ok(())
            }
            Err(fault) => {
                self.stats.rejected += 1;
                Err(fault)
            }
        }
    }
}

/// Lifecycle event recorded by [`TracedDma`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaTraceEvent {
    /// Transfer was accepted by the channel and assigned `ticket`.
    Submitted {
        ticket: DmaTicket,
        len: usize,
        direction: DmaDirection,
    },
    /// Transfer completed with `bytes_transferred` bytes.
    Completed {
        ticket: DmaTicket,
        bytes_transferred: usize,
    },
    /// Transfer was aborted and moved toward quarantine.
    Aborted { ticket: DmaTicket },
    /// Operation returned a [`DmaFault`].
    Faulted { fault: DmaFault },
}

/// Sink observing [`DmaTraceEvent`] transitions emitted by [`TracedDma`].
pub trait DmaTraceSink {
    /// Records one lifecycle event.
    fn record(&mut self, event: DmaTraceEvent);
}

impl<S: DmaTraceSink + ?Sized> DmaTraceSink for &mut S {
    fn record(&mut self, event: DmaTraceEvent) {
        (**self).record(event);
    }
}

/// Fixed-capacity ring buffer implementing [`DmaTraceSink`] without heap allocation.
pub struct DmaRingTrace<const N: usize> {
    entries: [Option<DmaTraceEvent>; N],
    head: usize,
    len: usize,
}

impl<const N: usize> DmaRingTrace<N> {
    /// Primary code-free constructor creating an empty trace ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; N],
            head: 0,
            len: 0,
        }
    }

    /// Returns the number of retained events (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events have been recorded yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the `index`-th retained event in FIFO order (`0` is oldest).
    #[must_use]
    pub fn get(&self, index: usize) -> Option<DmaTraceEvent> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        self.entries[(start + index) % N]
    }
}

impl<const N: usize> Default for DmaRingTrace<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DmaTraceSink for DmaRingTrace<N> {
    fn record(&mut self, event: DmaTraceEvent) {
        if N == 0 {
            return;
        }
        self.entries[self.head] = Some(event);
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
}

/// Decorator emitting [`DmaTraceEvent`] records into `sink` for every DMA operation.
pub struct TracedDma<C, S> {
    inner: C,
    sink: S,
}

impl<C, S> TracedDma<C, S> {
    /// Primary code-free constructor pairing `inner` with trace `sink`.
    #[must_use]
    pub const fn new(inner: C, sink: S) -> Self {
        Self { inner, sink }
    }

    /// Borrows the trace `sink` immutably.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }

    /// Unwraps and returns `(inner, sink)`.
    #[must_use]
    pub fn into_parts(self) -> (C, S) {
        (self.inner, self.sink)
    }
}

impl<C: DmaChannel, S: DmaTraceSink> DmaChannel for TracedDma<C, S> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        match self.inner.submit(request) {
            Ok(ticket) => {
                self.sink.record(DmaTraceEvent::Submitted {
                    ticket,
                    len: request.range().len(),
                    direction: request.direction(),
                });
                Ok(ticket)
            }
            Err(fault) => {
                self.sink.record(DmaTraceEvent::Faulted { fault });
                Err(fault)
            }
        }
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        match self.inner.poll(ticket) {
            Ok(progress) => {
                if let TransferProgress::Completed { bytes_transferred } = progress {
                    self.sink.record(DmaTraceEvent::Completed {
                        ticket,
                        bytes_transferred,
                    });
                }
                Ok(progress)
            }
            Err(fault) => {
                self.sink.record(DmaTraceEvent::Faulted { fault });
                Err(fault)
            }
        }
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        match self.inner.abort(ticket) {
            Ok(()) => {
                self.sink.record(DmaTraceEvent::Aborted { ticket });
                Ok(())
            }
            Err(fault) => {
                self.sink.record(DmaTraceEvent::Faulted { fault });
                Err(fault)
            }
        }
    }
}

/// Cohesive safety envelope composing [`SealedDma`] around [`ValidatedDma`].
///
/// Guarantees that every submitted transfer is non-null, 64-byte cache-line aligned,
/// non-empty, overflow-free, and rejected immediately once the channel is sealed.
pub struct SafeDma<C> {
    inner: SealedDma<ValidatedDma<C>>,
}

impl<C> SafeDma<C> {
    const fn from_inner(inner: SealedDma<ValidatedDma<C>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `channel` in [`SealedDma<ValidatedDma<C>>`].
    #[must_use]
    pub const fn new(channel: C) -> Self {
        Self::from_inner(SealedDma::new(ValidatedDma::new(channel)))
    }

    /// Irreversibly seals this DMA channel against future submissions.
    pub fn seal(&mut self) {
        self.inner.seal();
    }

    /// Returns `true` when this channel has been sealed.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.inner.is_sealed()
    }

    /// Borrows the underlying raw channel `C` immutably.
    #[must_use]
    pub const fn inner(&self) -> &C {
        self.inner.inner().inner()
    }

    /// Unwraps and returns the underlying raw channel `C`.
    #[must_use]
    pub fn into_inner(self) -> C {
        self.inner.into_inner().into_inner()
    }
}

impl<C: DmaChannel> DmaChannel for SafeDma<C> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        self.inner.submit(request)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        self.inner.poll(ticket)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        self.inner.abort(ticket)
    }
}

#[derive(Clone, Copy, Debug)]
struct FakeSlot {
    ticket: DmaTicket,
    len: usize,
    pending_polls: usize,
}

/// Deterministic, fail-fast fake [`DmaChannel`] for host unit and integration testing.
pub struct FakeDma<const N: usize> {
    slots: [Option<FakeSlot>; N],
    next_id: u64,
    polls_until_complete: usize,
    next_submit_fault: Option<DmaFault>,
    next_poll_fault: Option<DmaFault>,
    next_abort_fault: Option<DmaFault>,
}

impl<const N: usize> FakeDma<N> {
    /// Primary code-free constructor creating a fake DMA channel completing on the first poll.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_latency(0)
    }

    /// Secondary constructor configuring `polls_until_complete` `Pending` responses before `Completed`.
    #[must_use]
    pub const fn with_latency(polls_until_complete: usize) -> Self {
        Self {
            slots: [None; N],
            next_id: 1,
            polls_until_complete,
            next_submit_fault: None,
            next_poll_fault: None,
            next_abort_fault: None,
        }
    }

    /// Arms a one-shot fault returned by the next `submit` call.
    pub fn fail_next_submit(&mut self, fault: DmaFault) {
        self.next_submit_fault = Some(fault);
    }

    /// Arms a one-shot fault returned by the next `poll` call.
    pub fn fail_next_poll(&mut self, fault: DmaFault) {
        self.next_poll_fault = Some(fault);
    }

    /// Arms a one-shot fault returned by the next `abort` call.
    pub fn fail_next_abort(&mut self, fault: DmaFault) {
        self.next_abort_fault = Some(fault);
    }

    /// Returns the number of currently active in-flight slots.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.is_some()).count()
    }
}

impl<const N: usize> Default for FakeDma<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DmaChannel for FakeDma<N> {
    fn submit(&mut self, request: DmaRequest) -> Result<DmaTicket, DmaFault> {
        if let Some(fault) = self.next_submit_fault.take() {
            return Err(fault);
        }
        let slot_idx = self
            .slots
            .iter()
            .position(Option::is_none)
            .expect("FakeDma slot capacity overflowed during test");
        let ticket = DmaTicket::new(self.next_id);
        self.next_id += 1;
        self.slots[slot_idx] = Some(FakeSlot {
            ticket,
            len: request.range().len(),
            pending_polls: self.polls_until_complete,
        });
        Ok(ticket)
    }

    fn poll(&mut self, ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
        if let Some(fault) = self.next_poll_fault.take() {
            return Err(fault);
        }
        let Some(idx) = self
            .slots
            .iter()
            .position(|slot| matches!(slot, Some(entry) if entry.ticket == ticket))
        else {
            return Err(DmaFault::UnknownTicket);
        };
        if let Some(entry) = self.slots[idx].as_mut() {
            if entry.pending_polls > 0 {
                entry.pending_polls -= 1;
                return Ok(TransferProgress::Pending);
            }
            let len = entry.len;
            self.slots[idx] = None;
            return Ok(TransferProgress::Completed {
                bytes_transferred: len,
            });
        }
        Err(DmaFault::UnknownTicket)
    }

    fn abort(&mut self, ticket: DmaTicket) -> Result<(), DmaFault> {
        if let Some(fault) = self.next_abort_fault.take() {
            return Err(fault);
        }
        let Some(idx) = self
            .slots
            .iter()
            .position(|slot| matches!(slot, Some(entry) if entry.ticket == ticket))
        else {
            return Err(DmaFault::UnknownTicket);
        };
        self.slots[idx] = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::{CapSlot, DmaHandle};

    use super::*;
    use crate::coherency::{CacheAction, CacheEvent, FakeCache};
    use crate::types::DmaRange;

    fn sample_request(addr: u64, len: usize, dir: DmaDirection) -> DmaRequest {
        DmaRequest::new(
            DmaHandle::new(CapSlot::new(4)),
            CapSlot::new(1),
            DmaAddress::new(addr),
            DmaRange::full(len),
            dir,
        )
    }

    #[test]
    fn safe_capped_coherent_counted_and_traced_dma_decorators_compose() {
        let base = FakeDma::<4>::with_latency(1);
        let mut safe = SafeDma::new(base);
        let mut capped = CappedDma::new(&mut safe as &mut dyn DmaChannel, 2, 3);
        let mut coherent =
            CoherentDma::<_, _, 4>::new(&mut capped as &mut dyn DmaChannel, FakeCache::<8>::new());
        let mut counted = CountedDma::new(&mut coherent as &mut dyn DmaChannel);
        let mut traced = TracedDma::new(
            &mut counted as &mut dyn DmaChannel,
            DmaRingTrace::<8>::new(),
        );

        // Misaligned bus address rejected by ValidatedDma inside SafeDma:
        assert_eq!(
            traced.submit(sample_request(0x4000_0020, 64, DmaDirection::ToDevice)),
            Err(DmaFault::MisalignedAddress)
        );

        // Valid Bidirectional transfer:
        let ticket = traced
            .submit(sample_request(
                0x4000_1000,
                128,
                DmaDirection::Bidirectional,
            ))
            .unwrap();
        assert_eq!(traced.poll(ticket), Ok(TransferProgress::Pending));
        assert_eq!(
            traced.poll(ticket),
            Ok(TransferProgress::Completed {
                bytes_transferred: 128
            })
        );

        let (_, trace) = traced.into_parts();
        let stats = counted.stats();
        assert_eq!(stats.submitted(), 1);
        assert_eq!(stats.completed(), 1);
        assert_eq!(stats.rejected(), 1);
        assert_eq!(stats.bytes_transferred(), 128);
        assert_eq!(trace.len(), 3);
        assert_eq!(
            trace.get(0),
            Some(DmaTraceEvent::Faulted {
                fault: DmaFault::MisalignedAddress
            })
        );
        assert_eq!(
            trace.get(1),
            Some(DmaTraceEvent::Submitted {
                ticket,
                len: 128,
                direction: DmaDirection::Bidirectional
            })
        );
        assert_eq!(
            trace.get(2),
            Some(DmaTraceEvent::Completed {
                ticket,
                bytes_transferred: 128
            })
        );

        let (_, cache) = coherent.into_parts();
        assert_eq!(cache.len(), 2);
        assert_eq!(
            cache.get(0),
            Some(CacheEvent::new(
                CacheAction::Clean,
                DmaAddress::new(0x4000_1000),
                128
            ))
        );
        assert_eq!(
            cache.get(1),
            Some(CacheEvent::new(
                CacheAction::Invalidate,
                DmaAddress::new(0x4000_1000),
                128
            ))
        );
        assert_eq!(capped.in_flight(), 0);
        assert_eq!(capped.remaining_submissions(), 2);
    }

    #[test]
    fn sealed_dma_blocks_new_submissions_while_allowing_in_flight_drain_and_abort() {
        let mut safe = SafeDma::new(FakeDma::<4>::with_latency(0));
        let t1 = safe
            .submit(sample_request(0x4000_2000, 64, DmaDirection::FromDevice))
            .unwrap();
        let t2 = safe
            .submit(sample_request(0x4000_3000, 64, DmaDirection::ToDevice))
            .unwrap();

        safe.seal();
        assert!(safe.is_sealed());
        assert_eq!(
            safe.submit(sample_request(0x4000_4000, 64, DmaDirection::ToDevice)),
            Err(DmaFault::ChannelSealed)
        );
        assert_eq!(
            safe.poll(t1),
            Ok(TransferProgress::Completed {
                bytes_transferred: 64
            })
        );
        assert_eq!(safe.abort(t2), Ok(()));
    }

    #[test]
    fn capped_dma_enforces_in_flight_ceiling_and_submission_budget() {
        let mut capped = CappedDma::new(FakeDma::<4>::new(), 1, 2);
        let req = sample_request(0x4000_0000, 64, DmaDirection::ToDevice);

        let t1 = capped.submit(req).unwrap();
        assert_eq!(capped.submit(req), Err(DmaFault::InFlightLimitReached));
        assert_eq!(
            capped.poll(t1),
            Ok(TransferProgress::Completed {
                bytes_transferred: 64
            })
        );

        let t2 = capped.submit(req).unwrap();
        assert_eq!(capped.abort(t2), Ok(()));
        assert_eq!(capped.submit(req), Err(DmaFault::SubmissionBudgetExhausted));
    }

    #[test]
    fn dma_ring_trace_wraps_around_preserving_latest_events() {
        let mut ring = DmaRingTrace::<2>::new();
        ring.record(DmaTraceEvent::Aborted {
            ticket: DmaTicket::new(1),
        });
        ring.record(DmaTraceEvent::Aborted {
            ticket: DmaTicket::new(2),
        });
        ring.record(DmaTraceEvent::Aborted {
            ticket: DmaTicket::new(3),
        });
        assert_eq!(ring.len(), 2);
        assert_eq!(
            ring.get(0),
            Some(DmaTraceEvent::Aborted {
                ticket: DmaTicket::new(2)
            })
        );
        assert_eq!(
            ring.get(1),
            Some(DmaTraceEvent::Aborted {
                ticket: DmaTicket::new(3)
            })
        );
        assert_eq!(ring.get(2), None);
    }

    #[test]
    #[should_panic(expected = "FakeDma slot capacity overflowed")]
    fn fk_dma_fails_fast_when_slot_capacity_overflows() {
        let mut fake = FakeDma::<1>::new();
        let _ = fake
            .submit(sample_request(0x4000_0000, 64, DmaDirection::ToDevice))
            .unwrap();
        let _ = fake.submit(sample_request(0x4000_1000, 64, DmaDirection::ToDevice));
    }
}
