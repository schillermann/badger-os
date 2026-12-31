#![forbid(unsafe_code)]

use crate::wire::{IpcStatus, IpcVerb, WireFrame};

/// Minimal single-method user-space syscall transport contract.
///
/// Mirrors Badger OS's single unified IPC primitive: every user-space kernel transition
/// submits one 8-register [`WireFrame`] (`x0..x7` / `a0..a7`) and receives one [`WireFrame`]
/// back. Concrete adapters (such as `Aarch64Gate`) execute the architectural trap instruction,
/// while decorators and [`FakeGate`] compose policies and deterministic host testing.
pub trait SyscallGate {
    /// Submits `outbound` across the syscall boundary and returns the kernel's reply [`WireFrame`].
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame;
}

impl<G: SyscallGate + ?Sized> SyscallGate for &mut G {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        (**self).invoke(outbound)
    }
}

/// Sink observing outbound and inbound [`WireFrame`] pairs from [`TracedGate`].
pub trait TraceSink {
    /// Records a single completed syscall exchange.
    fn record(&mut self, outbound: WireFrame, inbound: WireFrame);
}

impl<S: TraceSink + ?Sized> TraceSink for &mut S {
    fn record(&mut self, outbound: WireFrame, inbound: WireFrame) {
        (**self).record(outbound, inbound);
    }
}

/// Captured `(outbound, inbound)` syscall exchange stored inside [`RingTrace`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TraceEntry {
    outbound: WireFrame,
    inbound: WireFrame,
}

impl TraceEntry {
    /// Primary code-free constructor pairing an `outbound` request and its `inbound` reply.
    #[must_use]
    pub const fn new(outbound: WireFrame, inbound: WireFrame) -> Self {
        Self { outbound, inbound }
    }

    /// Returns the outbound [`WireFrame`] submitted to the gate.
    #[must_use]
    pub const fn outbound(self) -> WireFrame {
        self.outbound
    }

    /// Returns the inbound [`WireFrame`] returned by the gate.
    #[must_use]
    pub const fn inbound(self) -> WireFrame {
        self.inbound
    }
}

/// Fixed-capacity ring buffer implementing [`TraceSink`] without heap allocation.
pub struct RingTrace<const N: usize> {
    entries: [TraceEntry; N],
    head: usize,
    len: usize,
}

impl<const N: usize> RingTrace<N> {
    const EMPTY_ENTRY: TraceEntry = TraceEntry::new(
        WireFrame::from_raw([0; 6], 0, 0),
        WireFrame::from_raw([0; 6], 0, 0),
    );

    /// Primary code-free constructor creating an empty fixed-capacity trace ring.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [Self::EMPTY_ENTRY; N],
            head: 0,
            len: 0,
        }
    }

    /// Returns the number of retained trace entries (`<= N`).
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no trace entries have been recorded yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the `index`-th retained entry in FIFO order (`0` is the oldest retained entry).
    #[must_use]
    pub fn get(&self, index: usize) -> Option<TraceEntry> {
        if index >= self.len || N == 0 {
            return None;
        }
        let start = (self.head + N - self.len) % N;
        Some(self.entries[(start + index) % N])
    }
}

impl<const N: usize> Default for RingTrace<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> TraceSink for RingTrace<N> {
    fn record(&mut self, outbound: WireFrame, inbound: WireFrame) {
        if N == 0 {
            return;
        }
        self.entries[self.head] = TraceEntry::new(outbound, inbound);
        self.head = (self.head + 1) % N;
        if self.len < N {
            self.len += 1;
        }
    }
}

/// Decorator rejecting unrecognized [`IpcVerb::Unknown`] requests fail-fast before trapping.
pub struct ValidatedGate<G> {
    inner: G,
}

impl<G> ValidatedGate<G> {
    /// Primary code-free constructor wrapping `inner`.
    #[must_use]
    pub const fn new(inner: G) -> Self {
        Self { inner }
    }
}

impl<G: SyscallGate> SyscallGate for ValidatedGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        if matches!(outbound.verb(), IpcVerb::Unknown(_)) {
            return WireFrame::status_only(IpcStatus::InvalidVerb);
        }
        self.inner.invoke(outbound)
    }
}

/// Decorator allowing deterministic sealing of a [`SyscallGate`] after shutdown or revocation.
pub struct SealedGate<G> {
    inner: G,
    sealed: bool,
}

impl<G> SealedGate<G> {
    const fn from_parts(inner: G, sealed: bool) -> Self {
        Self { inner, sealed }
    }

    /// Secondary code-free constructor wrapping an active (unsealed) `inner` gate.
    #[must_use]
    pub const fn new(inner: G) -> Self {
        Self::from_parts(inner, false)
    }

    /// Permanently seals this gate so all subsequent invocations fail with [`IpcStatus::EndpointClosed`].
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// Returns `true` once [`Self::seal`] has been invoked.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.sealed
    }
}

impl<G: SyscallGate> SyscallGate for SealedGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        if self.sealed {
            return WireFrame::status_only(IpcStatus::EndpointClosed);
        }
        self.inner.invoke(outbound)
    }
}

/// Decorator bounding the total number of syscalls forwarded to `inner`.
pub struct CappedGate<G> {
    inner: G,
    remaining: usize,
}

impl<G> CappedGate<G> {
    /// Primary code-free constructor granting `budget` invocations to `inner`.
    #[must_use]
    pub const fn new(budget: usize, inner: G) -> Self {
        Self {
            inner,
            remaining: budget,
        }
    }

    /// Returns the remaining invocation budget.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.remaining
    }
}

impl<G: SyscallGate> SyscallGate for CappedGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        if self.remaining == 0 {
            return WireFrame::status_only(IpcStatus::WouldBlock);
        }
        self.remaining -= 1;
        self.inner.invoke(outbound)
    }
}

/// Decorator retrying [`IpcStatus::WouldBlock`] responses up to `max_retries` times.
pub struct RetriedGate<G> {
    inner: G,
    max_retries: usize,
}

impl<G> RetriedGate<G> {
    /// Primary code-free constructor allowing up to `max_retries` retries on `WouldBlock`.
    #[must_use]
    pub const fn new(max_retries: usize, inner: G) -> Self {
        Self { inner, max_retries }
    }
}

impl<G: SyscallGate> SyscallGate for RetriedGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let mut attempts = 0;
        loop {
            let reply = self.inner.invoke(outbound);
            if reply.status() != IpcStatus::WouldBlock || attempts >= self.max_retries {
                return reply;
            }
            attempts += 1;
        }
    }
}

/// Decorator recording syscall telemetry counters (`invocations`, `delivered`, `errors`).
pub struct CountedGate<G> {
    inner: G,
    invocations: u64,
    delivered: u64,
    errors: u64,
}

impl<G> CountedGate<G> {
    const fn from_parts(inner: G, invocations: u64, delivered: u64, errors: u64) -> Self {
        Self {
            inner,
            invocations,
            delivered,
            errors,
        }
    }

    /// Secondary code-free constructor starting with zeroed counters.
    #[must_use]
    pub const fn new(inner: G) -> Self {
        Self::from_parts(inner, 0, 0, 0)
    }

    /// Returns total invocations forwarded through this gate.
    #[must_use]
    pub const fn invocations(&self) -> u64 {
        self.invocations
    }

    /// Returns total replies with [`IpcStatus::Delivered`].
    #[must_use]
    pub const fn delivered(&self) -> u64 {
        self.delivered
    }

    /// Returns total replies with any non-`Delivered` [`IpcStatus`].
    #[must_use]
    pub const fn errors(&self) -> u64 {
        self.errors
    }
}

impl<G: SyscallGate> SyscallGate for CountedGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let inbound = self.inner.invoke(outbound);
        self.invocations = self.invocations.saturating_add(1);
        if inbound.status() == IpcStatus::Delivered {
            self.delivered = self.delivered.saturating_add(1);
        } else {
            self.errors = self.errors.saturating_add(1);
        }
        inbound
    }
}

/// Decorator forwarding every `(outbound, inbound)` exchange to a [`TraceSink`].
pub struct TracedGate<G, S> {
    inner: G,
    sink: S,
}

impl<G, S> TracedGate<G, S> {
    /// Primary code-free constructor pairing `inner` with trace `sink`.
    #[must_use]
    pub const fn new(inner: G, sink: S) -> Self {
        Self { inner, sink }
    }

    /// Borrows the underlying trace sink for inspection.
    #[must_use]
    pub const fn sink(&self) -> &S {
        &self.sink
    }
}

impl<G: SyscallGate, S: TraceSink> SyscallGate for TracedGate<G, S> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        let inbound = self.inner.invoke(outbound);
        self.sink.record(outbound, inbound);
        inbound
    }
}

/// Safe envelope composing [`SealedGate`] over [`ValidatedGate`].
pub struct SafeGate<G> {
    inner: SealedGate<ValidatedGate<G>>,
}

impl<G> SafeGate<G> {
    const fn from_inner(inner: SealedGate<ValidatedGate<G>>) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor wrapping `raw` in sealing and verb-validation protection.
    #[must_use]
    pub const fn new(raw: G) -> Self {
        Self::from_inner(SealedGate::new(ValidatedGate::new(raw)))
    }

    /// Permanently seals this safe gate against further syscalls.
    pub fn seal(&mut self) {
        self.inner.seal();
    }

    /// Returns `true` when this safe gate has been sealed.
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.inner.is_sealed()
    }
}

impl<G: SyscallGate> SyscallGate for SafeGate<G> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        self.inner.invoke(outbound)
    }
}

/// Deterministic fixed-capacity fake [`SyscallGate`] for host unit tests.
///
/// Serves scripted [`WireFrame`] replies in FIFO order and captures every outbound
/// [`WireFrame`] submitted by the code under test, failing fast on capacity overflow.
pub struct FakeGate<const N: usize> {
    responses: [WireFrame; N],
    response_count: usize,
    response_cursor: usize,
    recorded: [WireFrame; N],
    recorded_count: usize,
}

impl<const N: usize> FakeGate<N> {
    const EMPTY_FRAME: WireFrame = WireFrame::from_raw([0; 6], 0, 0);

    const fn from_parts(
        responses: [WireFrame; N],
        response_count: usize,
        response_cursor: usize,
        recorded: [WireFrame; N],
        recorded_count: usize,
    ) -> Self {
        Self {
            responses,
            response_count,
            response_cursor,
            recorded,
            recorded_count,
        }
    }

    /// Secondary code-free constructor with an empty response queue (returns `EndpointClosed` if invoked).
    #[must_use]
    pub const fn empty() -> Self {
        Self::from_parts([Self::EMPTY_FRAME; N], 0, 0, [Self::EMPTY_FRAME; N], 0)
    }

    /// Secondary code-free constructor seeded with `response_count` scripted replies in `responses`.
    #[must_use]
    pub const fn scripted(responses: [WireFrame; N], response_count: usize) -> Self {
        Self::from_parts(responses, response_count, 0, [Self::EMPTY_FRAME; N], 0)
    }

    /// Appends a scripted [`WireFrame`] reply to the FIFO queue, failing fast if capacity `N` is exceeded.
    pub fn enqueue(&mut self, reply: WireFrame) {
        assert!(
            self.response_count < N,
            "FakeGate response queue capacity ({N}) exceeded"
        );
        self.responses[self.response_count] = reply;
        self.response_count += 1;
    }

    /// Returns the number of recorded outbound [`WireFrame`] invocations.
    #[must_use]
    pub const fn recorded_count(&self) -> usize {
        self.recorded_count
    }

    /// Returns the `index`-th recorded outbound [`WireFrame`].
    #[must_use]
    pub fn recorded(&self, index: usize) -> Option<WireFrame> {
        if index < self.recorded_count {
            Some(self.recorded[index])
        } else {
            None
        }
    }
}

impl<const N: usize> SyscallGate for FakeGate<N> {
    fn invoke(&mut self, outbound: WireFrame) -> WireFrame {
        assert!(
            self.recorded_count < N,
            "FakeGate recorded invocation capacity ({N}) exceeded"
        );
        self.recorded[self.recorded_count] = outbound;
        self.recorded_count += 1;
        if self.response_cursor < self.response_count && self.response_cursor < N {
            let reply = self.responses[self.response_cursor];
            self.response_cursor += 1;
            reply
        } else {
            WireFrame::status_only(IpcStatus::EndpointClosed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{CapSlot, CapTransfer};

    #[test]
    fn safe_capped_retried_counted_and_traced_gate_decorators_compose() {
        let mut fk = FakeGate::<4>::empty();
        fk.enqueue(WireFrame::status_only(IpcStatus::WouldBlock));
        fk.enqueue(WireFrame::delivery([1, 2, 3, 4, 5, 6], CapTransfer::None));

        let mut traced = TracedGate::new(fk, RingTrace::<4>::new());
        let mut retried = RetriedGate::new(2, &mut traced as &mut dyn SyscallGate);
        let mut capped = CappedGate::new(2, &mut retried as &mut dyn SyscallGate);
        let mut counted = CountedGate::new(&mut capped as &mut dyn SyscallGate);
        let mut gate = SafeGate::new(&mut counted as &mut dyn SyscallGate);

        // Unknown verb rejected locally by ValidatedGate inside SafeGate without spending budget.
        let bad = WireFrame::request(
            IpcVerb::Unknown(0xfe),
            CapSlot::new(1),
            [0; 6],
            CapTransfer::None,
        );
        assert_eq!(gate.invoke(bad).status(), IpcStatus::InvalidVerb);

        // Valid request retries once on WouldBlock and succeeds on the second attempt.
        let good = WireFrame::request(IpcVerb::Call, CapSlot::new(1), [9; 6], CapTransfer::None);
        let reply = gate.invoke(good);
        assert_eq!(reply.status(), IpcStatus::Delivered);
        assert_eq!(reply.words(), &[1, 2, 3, 4, 5, 6]);

        // Seal rejects subsequent invocations with EndpointClosed.
        gate.seal();
        assert!(gate.is_sealed());
        assert_eq!(gate.invoke(good).status(), IpcStatus::EndpointClosed);
    }

    #[test]
    fn capped_and_counted_gates_track_budget_and_outcomes() {
        let mut fk = FakeGate::<4>::empty();
        fk.enqueue(WireFrame::delivery([7; 6], CapTransfer::None));
        fk.enqueue(WireFrame::status_only(IpcStatus::InvalidCapability));

        let mut gate = CountedGate::new(CappedGate::new(2, fk));
        let req = WireFrame::request(IpcVerb::Send, CapSlot::new(2), [0; 6], CapTransfer::None);

        assert_eq!(gate.invoke(req).status(), IpcStatus::Delivered);
        assert_eq!(gate.invoke(req).status(), IpcStatus::InvalidCapability);
        // Budget exhausted -> WouldBlock
        assert_eq!(gate.invoke(req).status(), IpcStatus::WouldBlock);

        assert_eq!(gate.invocations(), 3);
        assert_eq!(gate.delivered(), 1);
        assert_eq!(gate.errors(), 2);
    }

    #[test]
    fn ring_trace_wraps_around_preserving_latest_entries() {
        let mut fk = FakeGate::<4>::empty();
        for n in 1_u64..=3 {
            fk.enqueue(WireFrame::delivery([n; 6], CapTransfer::None));
        }
        let mut traced = TracedGate::new(fk, RingTrace::<2>::new());
        for n in 1_u64..=3 {
            let _ = traced.invoke(WireFrame::request(
                IpcVerb::Send,
                CapSlot::new(0),
                [n; 6],
                CapTransfer::None,
            ));
        }
        assert_eq!(traced.sink().len(), 2);
        assert_eq!(traced.sink().get(0).unwrap().inbound().words()[0], 2);
        assert_eq!(traced.sink().get(1).unwrap().inbound().words()[0], 3);
        assert!(traced.sink().get(2).is_none());
    }

    #[test]
    #[should_panic(expected = "FakeGate response queue capacity (1) exceeded")]
    fn fk_gate_fails_fast_when_response_capacity_overflows() {
        let mut fk = FakeGate::<1>::empty();
        fk.enqueue(WireFrame::status_only(IpcStatus::Delivered));
        fk.enqueue(WireFrame::status_only(IpcStatus::Delivered));
    }
}
