use core::fmt;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{IrqLine, SyscallPayload};
use crate::irq::IrqChip;
use crate::platform::Platform;

/// Classification of a synchronous protection or instruction fault trapped from execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// Virtual address has no valid translation entry.
    Unmapped,
    /// Translation exists, but `PageAccess` forbids the attempted operation (e.g. write to `Frozen` or `W^X` violation).
    PermissionDenied,
    /// Unaligned memory or instruction pointer access faulted by hardware.
    Alignment,
    /// Undefined, malformed, or breakpoint instruction executed in user space.
    IllegalInstruction,
    /// Unprivileged domain attempted a privileged or capability-gated system operation (e.g. direct `CNTPCT_EL0` read without `TimerCap`).
    PrivilegeViolation,
}

impl fmt::Display for FaultKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unmapped => f.write_str("unmapped"),
            Self::PermissionDenied => f.write_str("permission-denied"),
            Self::Alignment => f.write_str("alignment"),
            Self::IllegalInstruction => f.write_str("illegal-instruction"),
            Self::PrivilegeViolation => f.write_str("privilege-violation"),
        }
    }
}

/// Operation attempted by the CPU when a [`KernelEvent::PageFault`] occurred.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessAttempt {
    /// Instruction fetch (`X`).
    InstructionFetch,
    /// Data load (`R`).
    Read,
    /// Data store (`W`).
    Write,
}

impl fmt::Display for AccessAttempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InstructionFetch => f.write_str("exec"),
            Self::Read => f.write_str("read"),
            Self::Write => f.write_str("write"),
        }
    }
}

/// Encapsulated MMU page-fault record accompanying [`KernelEvent::PageFault`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageFaultRecord {
    address: u64,
    attempt: AccessAttempt,
    kind: FaultKind,
}

impl PageFaultRecord {
    /// Code-free constructor binding faulting `address`, `attempt`, and `kind`.
    pub const fn new(address: u64, attempt: AccessAttempt, kind: FaultKind) -> Self {
        Self {
            address,
            attempt,
            kind,
        }
    }

    /// Returns the faulting virtual address (`FAR_EL1` / `stval` / `CR2`).
    pub const fn address(self) -> u64 {
        self.address
    }

    /// Returns the attempted CPU access (`exec`, `read`, `write`).
    pub const fn attempt(self) -> AccessAttempt {
        self.attempt
    }

    /// Returns the architectural fault classification.
    pub const fn kind(self) -> FaultKind {
        self.kind
    }
}

impl fmt::Display for PageFaultRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "addr={:#018x} attempt={} kind={}",
            self.address, self.attempt, self.kind
        )
    }
}

/// Domain target receiving typed architectural notifications from [`KernelEvent::deliver`].
///
/// Contains strictly 4 methods (`< 5` per *Elegant Objects* §3.1); idle wakes carry no
/// architectural trap payload and require no target hook.
pub trait EventTarget<P: Platform> {
    /// Invoked when user space traps via the unified IPC syscall.
    fn on_syscall(&mut self, _payload: SyscallPayload, _platform: &mut P) {}

    /// Invoked when the hardware MMU traps a synchronous memory protection fault.
    fn on_page_fault(&mut self, _fault: PageFaultRecord, _platform: &mut P) {}

    /// Invoked when an asynchronous hardware interrupt is asserted on `irq`.
    fn on_interrupt(&mut self, _irq: IrqLine, _platform: &mut P) {}

    /// Invoked when the hardware timer advances by `delta_ns` nanoseconds.
    fn on_timer_tick(&mut self, _delta_ns: u64, _platform: &mut P) {}
}

/// Normalized, ISA-independent event delivered from a [`Platform`] into `badger-core`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelEvent {
    /// Unified IPC syscall trap from user space (`6` words + optional `CapTransfer`).
    Syscall(SyscallPayload),
    /// Synchronous memory fault trapped by the hardware MMU.
    PageFault(PageFaultRecord),
    /// Asynchronous hardware interrupt asserted on `IrqLine`.
    Interrupt(IrqLine),
    /// Monotonic timer tick advancing kernel timekeeping and scheduling quanta.
    TimerTick { delta_ns: u64 },
    /// Processor woke from an idle step with no architectural trap queued.
    IdleWake,
}

impl KernelEvent {
    /// Delivers this event to `target` (*Tell, Don't Ask*), confining variant matching
    /// to a single place inside [`KernelEvent`].
    pub fn deliver<P: Platform, T: EventTarget<P>>(self, platform: &mut P, target: &mut T) {
        match self {
            Self::Syscall(payload) => target.on_syscall(payload, platform),
            Self::PageFault(fault) => target.on_page_fault(fault, platform),
            Self::Interrupt(irq) => target.on_interrupt(irq, platform),
            Self::TimerTick { delta_ns } => target.on_timer_tick(delta_ns, platform),
            Self::IdleWake => {}
        }
    }
}

impl fmt::Display for KernelEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syscall(payload) => write!(
                f,
                "Syscall(w0={:#x}, cap={})",
                payload.words()[0],
                payload.transfer()
            ),
            Self::PageFault(fault) => write!(f, "PageFault({fault})"),
            Self::Interrupt(irq) => write!(f, "Interrupt({})", irq.raw()),
            Self::TimerTick { delta_ns } => write!(f, "TimerTick({delta_ns}ns)"),
            Self::IdleWake => f.write_str("IdleWake"),
        }
    }
}

/// Fixed-capacity `no_std` FIFO ring queue buffering [`KernelEvent`]s captured from traps.
pub struct EventQueue<const CAP: usize> {
    buf: [KernelEvent; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> EventQueue<CAP> {
    /// Code-free constructor creating an empty fixed-capacity event ring.
    pub const fn new() -> Self {
        Self {
            buf: [KernelEvent::IdleWake; CAP],
            head: 0,
            len: 0,
        }
    }

    /// Returns the number of queued events currently awaiting dispatch.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no events are queued.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Appends `event` to the tail of the queue, returning `Err(event)` if full.
    pub fn push(&mut self, event: KernelEvent) -> Result<(), KernelEvent> {
        if self.len >= CAP {
            return Err(event);
        }
        let tail = (self.head + self.len) % CAP;
        self.buf[tail] = event;
        self.len += 1;
        Ok(())
    }

    /// Removes and returns the oldest queued [`KernelEvent`], if any.
    pub fn pop(&mut self) -> Option<KernelEvent> {
        if self.len == 0 {
            return None;
        }
        let event = self.buf[self.head];
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        Some(event)
    }
}

impl<const CAP: usize> Default for EventQueue<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// Composable non-blocking source of normalized [`KernelEvent`]s.
///
/// Implementations ([`EventQueue`], [`IrqEventSource`], `LiveTrapChannel`) compose with
/// [`PrioritizedEventSource`], [`CappedEventSource`], and [`TracedEventSource`] decorators.
pub trait EventSource {
    /// Polls for the next pending [`KernelEvent`], returning `None` when idle.
    fn poll_event(&mut self) -> Option<KernelEvent>;
}

impl<S: EventSource + ?Sized> EventSource for &mut S {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        (**self).poll_event()
    }
}

impl<const CAP: usize> EventSource for EventQueue<CAP> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.pop()
    }
}

/// Adapter object projecting pending lines from an [`IrqChip`] as [`KernelEvent::Interrupt`].
pub struct IrqEventSource<I> {
    chip: I,
}

impl<I> IrqEventSource<I> {
    /// Code-free constructor binding `chip` as an [`EventSource`].
    pub const fn new(chip: I) -> Self {
        Self { chip }
    }
}

impl<I: IrqChip> EventSource for IrqEventSource<I> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.chip.claim_pending().map(KernelEvent::Interrupt)
    }
}

/// Composite [`EventSource`] draining `primary` before falling back to `secondary`.
pub struct PrioritizedEventSource<A, B> {
    primary: A,
    secondary: B,
}

impl<A, B> PrioritizedEventSource<A, B> {
    /// Code-free constructor prioritizing `primary` ahead of `secondary`.
    pub const fn new(primary: A, secondary: B) -> Self {
        Self { primary, secondary }
    }
}

impl<A: EventSource, B: EventSource> EventSource for PrioritizedEventSource<A, B> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.primary
            .poll_event()
            .or_else(|| self.secondary.poll_event())
    }
}

/// Decorator capping consecutive events drained from `origin` to `remaining` items.
///
/// Prevents bursty trap or interrupt queues from starving higher-level housekeeping.
pub struct CappedEventSource<S> {
    remaining: usize,
    origin: S,
}

impl<S> CappedEventSource<S> {
    /// Code-free constructor limiting `origin` to at most `budget` polled events.
    pub const fn new(budget: usize, origin: S) -> Self {
        Self {
            remaining: budget,
            origin,
        }
    }

    /// Returns the remaining poll budget.
    pub const fn remaining(&self) -> usize {
        self.remaining
    }
}

impl<S: EventSource> EventSource for CappedEventSource<S> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        if self.remaining == 0 {
            return None;
        }
        let event = self.origin.poll_event()?;
        self.remaining -= 1;
        Some(event)
    }
}

/// Diagnostic [`EventSource`] decorator logging every polled [`KernelEvent`] onto `console`.
pub struct TracedEventSource<S, C> {
    origin: S,
    console: C,
}

impl<S, C> TracedEventSource<S, C> {
    /// Code-free constructor wrapping `origin` with `[POLL ]` diagnostics onto `console`.
    pub const fn new(origin: S, console: C) -> Self {
        Self { origin, console }
    }
}

impl<S: EventSource, C: Console> EventSource for TracedEventSource<S, C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        let polled = self.origin.poll_event()?;
        Scribe::new(TaggedConsole::new(&mut self.console, "[POLL ] "))
            .inscribe_line(format_args!("{polled}"));
        Some(polled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::platform::FakePlatform;

    struct IrqProbe(Option<IrqLine>);

    impl<P: Platform> EventTarget<P> for IrqProbe {
        fn on_interrupt(&mut self, irq: IrqLine, _platform: &mut P) {
            self.0 = Some(irq);
        }
    }

    #[test]
    fn kernel_event_delivers_strictly_to_matching_target_hook() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<1, 1>::new("fake64", "EL1", caps);
        let mut probe = IrqProbe(None);

        KernelEvent::IdleWake.deliver(&mut platform, &mut probe);
        assert_eq!(probe.0, None);

        KernelEvent::Interrupt(IrqLine::new(42)).deliver(&mut platform, &mut probe);
        assert_eq!(probe.0, Some(IrqLine::new(42)));
    }

    #[test]
    fn event_queue_preserves_fifo_order_across_wraparound() {
        let mut queue = EventQueue::<2>::new();
        assert!(queue.is_empty());

        queue.push(KernelEvent::Interrupt(IrqLine::new(1))).unwrap();
        queue.push(KernelEvent::Interrupt(IrqLine::new(2))).unwrap();
        assert_eq!(
            queue.push(KernelEvent::IdleWake),
            Err(KernelEvent::IdleWake)
        );

        assert_eq!(queue.pop(), Some(KernelEvent::Interrupt(IrqLine::new(1))));
        queue.push(KernelEvent::Interrupt(IrqLine::new(3))).unwrap();
        assert_eq!(queue.pop(), Some(KernelEvent::Interrupt(IrqLine::new(2))));
        assert_eq!(queue.pop(), Some(KernelEvent::Interrupt(IrqLine::new(3))));
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn prioritized_capped_and_traced_event_sources_compose() {
        use crate::console::FakeConsole;
        use crate::irq::FakeIrqChip;

        let mut sync_queue = EventQueue::<4>::new();
        sync_queue
            .push(KernelEvent::TimerTick { delta_ns: 100 })
            .unwrap();

        let mut irq_chip = FakeIrqChip::<16, 4>::new();
        irq_chip.unmask(IrqLine::new(5)).unwrap();
        irq_chip.raise(IrqLine::new(5));
        irq_chip.raise(IrqLine::new(5));

        let mut log = FakeConsole::<256>::new();
        {
            let mut irq_events = IrqEventSource::new(&mut irq_chip);
            let mut prioritized = PrioritizedEventSource::new(
                &mut sync_queue as &mut dyn EventSource,
                &mut irq_events as &mut dyn EventSource,
            );
            let mut capped = CappedEventSource::new(2, &mut prioritized as &mut dyn EventSource);
            let mut source = TracedEventSource::new(&mut capped as &mut dyn EventSource, &mut log);

            // Primary queue drained before secondary IRQ chip:
            assert_eq!(
                source.poll_event(),
                Some(KernelEvent::TimerTick { delta_ns: 100 })
            );
            assert_eq!(
                source.poll_event(),
                Some(KernelEvent::Interrupt(IrqLine::new(5)))
            );
            // Budget of 2 reached; 2nd IRQ remains buffered cleanly:
            assert_eq!(source.poll_event(), None);
        }

        let rendered = log.text().unwrap();
        assert!(rendered.contains("[POLL ] TimerTick(100ns)\n"));
        assert!(rendered.contains("[POLL ] Interrupt(5)\n"));
    }
}
