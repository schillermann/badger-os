use core::fmt;

use crate::captable::{Capability, EndpointId, IrqCap};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{
    CapTransfer, DomainId, IpcStatus, IpcVerb, IrqLine, MonotonicClock, SyscallPayload, VirtualPage,
};
use crate::event::{EventTarget, KernelEvent, PageFaultRecord};
use crate::ipc::{EndpointBank, IpcFault, IpcPortal};
use crate::platform::{KernelIntent, Platform, PlatformFault};
use crate::process::{
    AdvanceOutcome, ProcessCapOp, ProcessCapOutcome, ProcessDma, ProcessFault, ProcessMemoryOp,
    ProcessMemoryOutcome, ProcessSpace, ProcessStep,
};
use crate::quarantine::{QuarantinedFrames, StreamResetProof};
use crate::reaction::{Reaction, TimeSource};
use crate::schedule::{BlockReason, ExitReason, ScheduleDecision, TaskTransition};

/// Maximum IRQ lines purged from a single domain upon crash or termination.
pub const MAX_PURGED_IRQS: usize = 16;

/// Fixed-capacity `no_std` value object listing [`IrqLine`]s detached when a driver terminates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PurgedIrqs {
    lines: [IrqLine; MAX_PURGED_IRQS],
    len: usize,
}

impl PurgedIrqs {
    const fn from_parts(lines: [IrqLine; MAX_PURGED_IRQS], len: usize) -> Self {
        Self { lines, len }
    }

    /// Secondary code-free constructor creating an empty purged IRQ list.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([IrqLine::new(0); MAX_PURGED_IRQS], 0)
    }

    fn push(&mut self, irq: IrqLine) {
        assert!(
            self.len < MAX_PURGED_IRQS,
            "PurgedIrqs capacity invariant violated"
        );
        self.lines[self.len] = irq;
        self.len += 1;
    }

    /// Returns the slice of detached hardware [`IrqLine`]s that must be masked in silicon.
    #[must_use]
    pub fn lines(&self) -> &[IrqLine] {
        &self.lines[..self.len]
    }

    /// Returns `true` when no IRQ lines were bound to the purged domain.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for PurgedIrqs {
    fn default() -> Self {
        Self::new()
    }
}

/// Cohesive routing command submitted to [`IrqLines::handle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqOrder {
    /// Driver `domain` invoked `IpcVerb::IrqWait` on its bound `irq`.
    Wait { domain: DomainId, irq: IrqLine },
    /// Driver `domain` invoked `IpcVerb::IrqAck` after servicing `irq` in user space.
    Ack { domain: DomainId, irq: IrqLine },
    /// Hardware interrupt controller asserted `irq` at `EL1`.
    HardwareAssert { irq: IrqLine },
}

impl fmt::Display for IrqOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wait { domain, irq } => {
                write!(f, "wait(dom={}, irq={})", domain.raw(), irq.raw())
            }
            Self::Ack { domain, irq } => write!(f, "ack(dom={}, irq={})", domain.raw(), irq.raw()),
            Self::HardwareAssert { irq } => write!(f, "hw_irq({})", irq.raw()),
        }
    }
}

/// Action directive returned by [`IrqLines::handle`] (*Tell, Don't Ask*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqDirective {
    /// A hardware IRQ was already latched while the driver ran; imbue `irq` without blocking.
    DeliverImmediately { irq: IrqLine },
    /// No IRQ pending yet; park caller in `BlockReason::IrqWait(irq)` (and unmask if first wait).
    ParkWaiter { irq: IrqLine, unmask: bool },
    /// Hardware IRQ arrived while `domain` waited; mask + EOI hardware and wake `domain`.
    WakeWaiter { domain: DomainId, irq: IrqLine },
    /// Hardware IRQ arrived while driver ran; mask + EOI hardware and latch until `IrqWait`.
    Latched { irq: IrqLine },
    /// Driver acknowledged servicing `irq`; unmask hardware line to receive the next signal.
    Rearmed { irq: IrqLine },
    /// No user-space driver owns `irq`; delegate to kernel default IRQ handling.
    Unbound { irq: IrqLine },
}

/// Failure reason returned by [`IrqLines`] or [`DriverPortal`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrqRouteFault {
    /// Fixed-capacity router table has no free binding slots remaining.
    RouterFull,
    /// Target [`IrqLine`] is already bound exclusively to a driver domain.
    LineAlreadyBound,
    /// Target [`IrqLine`] has no active user-space driver binding.
    LineNotBound,
    /// Calling [`DomainId`] does not own the binding for the target [`IrqLine`].
    NotOwner,
    /// Driver invoked `IrqWait` again before acknowledging the previously delivered IRQ.
    AckRequired,
    /// Driver invoked `IrqAck` when no delivered IRQ was awaiting acknowledgement.
    NotAwaitingAck,
    /// Requested [`IrqLine`] exceeds [`BoundedIrqLines`]'s configured ceiling.
    LineOutOfRange,
    /// Router has been frozen by [`SealedIrqLines`].
    RouterSealed,
    /// Active IRQ binding count reached [`CappedIrqLines`]'s ceiling.
    QuotaExceeded,
    /// Underlying [`ProcessSpace`] rejected the capability or memory operation.
    Process(ProcessFault),
    /// Underlying [`Platform`] rejected applying a hardware IRQ intent.
    Platform(PlatformFault),
}

/// Hardware-blind user-space interrupt routing contract (`docs/ARCHITECTURE.md` §3.4 & §6.1).
///
/// Contains strictly 4 methods (`< 5` per *Elegant Objects* §3.1) and composes with
/// [`BoundedIrqLines`], [`CappedIrqLines`], [`SealedIrqLines`], [`CountedIrqLines`],
/// [`TracedIrqLines`], and [`SafeIrqLines`].
pub trait IrqLines {
    /// Exclusively binds hardware `irq` to user-space driver `domain`.
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault>;

    /// Detaches a single bound hardware `irq` (e.g. on transactional rollback).
    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault>;

    /// Advances the IRQ delivery state machine for `order` and returns the [`IrqDirective`] to enact.
    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault>;

    /// Detaches all [`IrqLine`]s owned by `domain` on crash/termination so hardware can mask them.
    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs;
}

impl<R: IrqLines + ?Sized> IrqLines for &mut R {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        (**self).bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        (**self).unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        (**self).handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        (**self).purge_domain(domain)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinePhase {
    Unarmed,
    Armed,
    Waiting,
    PendingUnclaimed,
    AwaitingAck,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IrqBinding {
    domain: DomainId,
    irq: IrqLine,
    phase: LinePhase,
}

impl IrqBinding {
    const fn new(domain: DomainId, irq: IrqLine) -> Self {
        Self {
            domain,
            irq,
            phase: LinePhase::Unarmed,
        }
    }
}

/// Concrete fixed-capacity `no_std` [`IrqLines`] enforcing exclusive per-line driver ownership
/// and storm-free mask-on-assert / unmask-on-ack level-triggered delivery discipline.
pub struct TableIrqLines<const MAX_LINES: usize> {
    slots: [Option<IrqBinding>; MAX_LINES],
}

impl<const MAX_LINES: usize> TableIrqLines<MAX_LINES> {
    /// Primary code-free constructor creating an empty IRQ router table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_LINES],
        }
    }

    fn slot_of_line(&self, irq: IrqLine) -> Option<usize> {
        self.slots
            .iter()
            .position(|entry| matches!(entry, Some(b) if b.irq == irq))
    }
}

impl<const MAX_LINES: usize> Default for TableIrqLines<MAX_LINES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_LINES: usize> IrqLines for TableIrqLines<MAX_LINES> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        if domain == DomainId::KERNEL {
            return Err(IrqRouteFault::NotOwner);
        }
        if self.slot_of_line(irq).is_some() {
            return Err(IrqRouteFault::LineAlreadyBound);
        }
        let free = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(IrqRouteFault::RouterFull)?;
        self.slots[free] = Some(IrqBinding::new(domain, irq));
        Ok(())
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        let idx = self.slot_of_line(irq).ok_or(IrqRouteFault::LineNotBound)?;
        self.slots[idx] = None;
        Ok(())
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        match order {
            IrqOrder::Wait { domain, irq } => {
                let idx = self.slot_of_line(irq).ok_or(IrqRouteFault::LineNotBound)?;
                let binding = self.slots[idx].as_mut().expect("verified IRQ binding slot");
                if binding.domain != domain {
                    return Err(IrqRouteFault::NotOwner);
                }
                match binding.phase {
                    LinePhase::Unarmed => {
                        binding.phase = LinePhase::Waiting;
                        Ok(IrqDirective::ParkWaiter { irq, unmask: true })
                    }
                    LinePhase::Armed => {
                        binding.phase = LinePhase::Waiting;
                        Ok(IrqDirective::ParkWaiter { irq, unmask: false })
                    }
                    LinePhase::PendingUnclaimed => {
                        binding.phase = LinePhase::AwaitingAck;
                        Ok(IrqDirective::DeliverImmediately { irq })
                    }
                    LinePhase::Waiting | LinePhase::AwaitingAck => Err(IrqRouteFault::AckRequired),
                }
            }
            IrqOrder::Ack { domain, irq } => {
                let idx = self.slot_of_line(irq).ok_or(IrqRouteFault::LineNotBound)?;
                let binding = self.slots[idx].as_mut().expect("verified IRQ binding slot");
                if binding.domain != domain {
                    return Err(IrqRouteFault::NotOwner);
                }
                if binding.phase != LinePhase::AwaitingAck {
                    return Err(IrqRouteFault::NotAwaitingAck);
                }
                binding.phase = LinePhase::Armed;
                Ok(IrqDirective::Rearmed { irq })
            }
            IrqOrder::HardwareAssert { irq } => {
                let Some(idx) = self.slot_of_line(irq) else {
                    return Ok(IrqDirective::Unbound { irq });
                };
                let binding = self.slots[idx].as_mut().expect("verified IRQ binding slot");
                match binding.phase {
                    LinePhase::Waiting => {
                        let domain = binding.domain;
                        binding.phase = LinePhase::AwaitingAck;
                        Ok(IrqDirective::WakeWaiter { domain, irq })
                    }
                    LinePhase::Unarmed
                    | LinePhase::Armed
                    | LinePhase::PendingUnclaimed
                    | LinePhase::AwaitingAck => {
                        binding.phase = LinePhase::PendingUnclaimed;
                        Ok(IrqDirective::Latched { irq })
                    }
                }
            }
        }
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        let mut purged = PurgedIrqs::new();
        for slot in &mut self.slots {
            if matches!(slot, Some(b) if b.domain == domain) {
                let removed = slot.take().expect("verified domain IRQ binding");
                purged.push(removed.irq);
            }
        }
        purged
    }
}

/// Decorator rejecting any [`IrqLine`] with `irq.raw() >= max_line` before touching `origin`.
pub struct BoundedIrqLines<R> {
    max_line: u32,
    origin: R,
}

impl<R> BoundedIrqLines<R> {
    /// Primary code-free constructor enforcing `irq.raw() < max_line` around `origin`.
    #[must_use]
    pub const fn new(max_line: u32, origin: R) -> Self {
        Self { max_line, origin }
    }

    const fn check_line(&self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        if irq.raw() < self.max_line {
            Ok(())
        } else {
            Err(IrqRouteFault::LineOutOfRange)
        }
    }
}

impl<R: IrqLines> IrqLines for BoundedIrqLines<R> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.check_line(irq)?;
        self.origin.bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.check_line(irq)?;
        self.origin.unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        let irq = match order {
            IrqOrder::Wait { irq, .. }
            | IrqOrder::Ack { irq, .. }
            | IrqOrder::HardwareAssert { irq } => irq,
        };
        self.check_line(irq)?;
        self.origin.handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        self.origin.purge_domain(domain)
    }
}

/// Decorator capping the maximum number of simultaneously bound user-space IRQ lines.
pub struct CappedIrqLines<R> {
    max_bound: u16,
    bound: u16,
    origin: R,
}

impl<R> CappedIrqLines<R> {
    const fn from_parts(max_bound: u16, bound: u16, origin: R) -> Self {
        Self {
            max_bound,
            bound,
            origin,
        }
    }

    /// Secondary code-free constructor capping simultaneous bindings at `max_bound`.
    #[must_use]
    pub const fn new(max_bound: u16, origin: R) -> Self {
        Self::from_parts(max_bound, 0, origin)
    }
}

impl<R: IrqLines> IrqLines for CappedIrqLines<R> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        if self.bound >= self.max_bound {
            return Err(IrqRouteFault::QuotaExceeded);
        }
        self.origin.bind(domain, irq)?;
        self.bound += 1;
        Ok(())
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.origin.unbind(irq)?;
        self.bound = self.bound.saturating_sub(1);
        Ok(())
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        self.origin.handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        let purged = self.origin.purge_domain(domain);
        let removed = purged.lines().len().min(u16::MAX as usize) as u16;
        self.bound = self.bound.saturating_sub(removed);
        purged
    }
}

/// Decorator freezing new IRQ driver bindings once [`Self::seal`] is invoked after boot.
pub struct SealedIrqLines<R> {
    sealed: bool,
    origin: R,
}

impl<R> SealedIrqLines<R> {
    const fn from_parts(sealed: bool, origin: R) -> Self {
        Self { sealed, origin }
    }

    /// Secondary code-free constructor wrapping `origin` in an unsealed state.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self::from_parts(false, origin)
    }

    /// Permanently freezes future [`IrqLines::bind`] calls.
    pub fn seal(&mut self) {
        self.sealed = true;
    }
}

impl<R: IrqLines> IrqLines for SealedIrqLines<R> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        if self.sealed {
            return Err(IrqRouteFault::RouterSealed);
        }
        self.origin.bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.origin.unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        self.origin.handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        self.origin.purge_domain(domain)
    }
}

/// Cohesive telemetry counters inside [`CountedIrqLines`].
struct IrqRouteTally {
    deliveries: usize,
    acks: usize,
    purges: usize,
}

impl IrqRouteTally {
    const fn new() -> Self {
        Self {
            deliveries: 0,
            acks: 0,
            purges: 0,
        }
    }
}

/// Telemetry [`IrqLines`] decorator counting user-space IRQ deliveries, acks, and purges.
pub struct CountedIrqLines<R> {
    tally: IrqRouteTally,
    origin: R,
}

impl<R> CountedIrqLines<R> {
    const fn from_parts(tally: IrqRouteTally, origin: R) -> Self {
        Self { tally, origin }
    }

    /// Secondary code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self::from_parts(IrqRouteTally::new(), origin)
    }

    /// Total interrupts delivered (`WakeWaiter` or `DeliverImmediately`) to user-space drivers.
    #[must_use]
    pub const fn delivery_count(&self) -> usize {
        self.tally.deliveries
    }

    /// Total `IrqAck` re-arms completed by user-space drivers.
    #[must_use]
    pub const fn ack_count(&self) -> usize {
        self.tally.acks
    }

    /// Total IRQ lines detached across domain terminations.
    #[must_use]
    pub const fn purge_count(&self) -> usize {
        self.tally.purges
    }
}

impl<R: IrqLines> IrqLines for CountedIrqLines<R> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.origin.bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.origin.unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        let directive = self.origin.handle(order)?;
        match directive {
            IrqDirective::WakeWaiter { .. } | IrqDirective::DeliverImmediately { .. } => {
                self.tally.deliveries += 1;
            }
            IrqDirective::Rearmed { .. } => {
                self.tally.acks += 1;
            }
            IrqDirective::ParkWaiter { .. }
            | IrqDirective::Latched { .. }
            | IrqDirective::Unbound { .. } => {}
        }
        Ok(directive)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        let purged = self.origin.purge_domain(domain);
        self.tally.purges += purged.lines().len();
        purged
    }
}

/// Diagnostic [`IrqLines`] decorator logging bindings, orders, and purges onto `console`.
pub struct TracedIrqLines<R, C> {
    origin: R,
    console: C,
}

impl<R, C> TracedIrqLines<R, C> {
    /// Primary code-free constructor wrapping `origin` with `[IRQD ]` logs onto `console`.
    #[must_use]
    pub const fn new(origin: R, console: C) -> Self {
        Self { origin, console }
    }
}

impl<R: IrqLines, C: Console> IrqLines for TracedIrqLines<R, C> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        let outcome = self.origin.bind(domain, irq);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQD ] ")).inscribe_line(format_args!(
            "bind(dom={}, irq={}) -> {outcome:?}",
            domain.raw(),
            irq.raw()
        ));
        outcome
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        let outcome = self.origin.unbind(irq);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQD ] "))
            .inscribe_line(format_args!("unbind(irq={}) -> {outcome:?}", irq.raw()));
        outcome
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        let outcome = self.origin.handle(order);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQD ] "))
            .inscribe_line(format_args!("{order} -> {outcome:?}"));
        outcome
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        let purged = self.origin.purge_domain(domain);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IRQD ] ")).inscribe_line(format_args!(
            "purge(dom={}) -> {} lines",
            domain.raw(),
            purged.lines().len()
        ));
        purged
    }
}

/// Safe [`IrqLines`] envelope composing [`BoundedIrqLines`] over [`CappedIrqLines`].
pub struct SafeIrqLines<R> {
    inner: BoundedIrqLines<CappedIrqLines<R>>,
}

impl<R> SafeIrqLines<R> {
    const fn from_inner(inner: BoundedIrqLines<CappedIrqLines<R>>) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor enforcing `max_line` and `max_bound` ceilings around `raw`.
    #[must_use]
    pub const fn new(max_line: u32, max_bound: u16, raw: R) -> Self {
        Self::from_inner(BoundedIrqLines::new(
            max_line,
            CappedIrqLines::new(max_bound, raw),
        ))
    }
}

impl<R: IrqLines> IrqLines for SafeIrqLines<R> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.inner.bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.inner.unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        self.inner.handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        self.inner.purge_domain(domain)
    }
}

/// First-class deterministic `no_std` fake [`IrqLines`] (`FakeIrqLines`) for unit testing.
pub struct FakeIrqLines<const MAX_LINES: usize = 8> {
    inner: CountedIrqLines<TableIrqLines<MAX_LINES>>,
}

impl<const MAX_LINES: usize> FakeIrqLines<MAX_LINES> {
    const fn from_inner(inner: CountedIrqLines<TableIrqLines<MAX_LINES>>) -> Self {
        Self { inner }
    }

    /// Secondary code-free `const fn` constructor creating an empty fake IRQ router.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_inner(CountedIrqLines::new(TableIrqLines::new()))
    }

    /// Returns total user-space IRQ deliveries observed in tests.
    #[cfg(test)]
    #[must_use]
    pub const fn delivery_count(&self) -> usize {
        self.inner.delivery_count()
    }

    /// Returns total `IrqAck` re-arms observed in tests.
    #[cfg(test)]
    #[must_use]
    pub const fn ack_count(&self) -> usize {
        self.inner.ack_count()
    }
}

impl<const MAX_LINES: usize> Default for FakeIrqLines<MAX_LINES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_LINES: usize> IrqLines for FakeIrqLines<MAX_LINES> {
    fn bind(&mut self, domain: DomainId, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.inner.bind(domain, irq)
    }

    fn unbind(&mut self, irq: IrqLine) -> Result<(), IrqRouteFault> {
        self.inner.unbind(irq)
    }

    fn handle(&mut self, order: IrqOrder) -> Result<IrqDirective, IrqRouteFault> {
        self.inner.handle(order)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIrqs {
        self.inner.purge_domain(domain)
    }
}

/// Classification returned by [`DriverPortal::deliver_hardware_irq`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareIrqOutcome {
    /// Hardware interrupt belonged to a user-space driver; line was masked + EOI'd and routed.
    Delivered(ScheduleDecision),
    /// Hardware interrupt was not bound to any user-space driver.
    Unbound(IrqLine),
}

/// Cohesive coordinator uniting [`ProcessSpace`] and [`IrqLines`] to serve capability-gated
/// user-space MMIO mappings (`MapMmio`) and interrupt delivery (`IrqWait` / `IrqAck`).
pub struct DriverPortal<'a, R, Q> {
    processes: &'a mut R,
    irqs: &'a mut Q,
}

impl<'a, R, Q> DriverPortal<'a, R, Q> {
    /// Primary code-free constructor binding `processes` and `irqs`.
    #[must_use]
    pub const fn new(processes: &'a mut R, irqs: &'a mut Q) -> Self {
        Self { processes, irqs }
    }
}

impl<R: ProcessSpace, Q: IrqLines> DriverPortal<'_, R, Q> {
    fn imbue<H: Platform>(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
        platform: &mut H,
    ) -> Result<(), IrqRouteFault> {
        self.processes
            .advance(ProcessStep::ImbueReply { domain, payload }, platform)
            .map(|_| ())
            .map_err(IrqRouteFault::Process)
    }

    fn transition<H: Platform>(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IrqRouteFault> {
        match self
            .processes
            .advance(ProcessStep::Transition { domain, action }, platform)
            .map_err(IrqRouteFault::Process)?
        {
            AdvanceOutcome::Scheduled(decision) => Ok(decision),
            AdvanceOutcome::Imbued
            | AdvanceOutcome::FaultContained(_)
            | AdvanceOutcome::IdleFaultIgnored => {
                unreachable!("ProcessStep::Transition always yields Scheduled")
            }
        }
    }

    /// Transactionally binds `irq` to `domain` in [`IrqLines`] and grants its [`IrqCap`].
    ///
    /// If `CapTable` admission fails (for instance because `domain` uses [`crate::SandboxProfile::APPLICATION`]),
    /// the router binding is rolled back so zero stale bindings remain.
    pub fn bind_driver_irq<H: Platform>(
        &mut self,
        domain: DomainId,
        irq: IrqLine,
        platform: &mut H,
    ) -> Result<crate::CapSlot, IrqRouteFault> {
        self.irqs.bind(domain, irq)?;
        match self.processes.apply_capability(
            ProcessCapOp::Grant {
                domain,
                cap: Capability::Irq(IrqCap::new(irq)),
            },
            platform,
        ) {
            Ok(ProcessCapOutcome::Granted(slot)) => Ok(slot),
            Ok(_) => unreachable!("ProcessCapOp::Grant always yields Granted"),
            Err(proc_err) => {
                let _ = self.irqs.unbind(irq);
                Err(IrqRouteFault::Process(proc_err))
            }
        }
    }

    /// Handles `MapMmio`, `IrqWait`, and `IrqAck` driver syscalls; returns `Ok(None)` for regular IPC verbs.
    pub fn execute_driver_syscall<H: Platform>(
        &mut self,
        origin: DomainId,
        request: SyscallPayload,
        platform: &mut H,
    ) -> Result<Option<ScheduleDecision>, IrqRouteFault> {
        let control = request.control();
        match control.verb() {
            IpcVerb::MapMmio => {
                let Ok(frame_offset) = usize::try_from(request.words()[0]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let Some(vpage) = VirtualPage::from_aligned(request.words()[1]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };

                match self.processes.apply_memory(
                    origin,
                    ProcessMemoryOp::MapMmio {
                        slot: control.channel(),
                        frame_offset,
                        vpage,
                    },
                    platform,
                ) {
                    Ok(ProcessMemoryOutcome::Mapped(_)) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_delivery(
                                [vpage.raw(), 0, 0, 0, 0, 0],
                                CapTransfer::None,
                            ),
                            platform,
                        )?;
                    }
                    Err(ProcessFault::Capability(_)) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                            platform,
                        )?;
                    }
                    Err(_) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                            platform,
                        )?;
                    }
                    Ok(_) => unreachable!("MapMmio always yields Mapped"),
                }
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            IpcVerb::IrqWait => {
                let irq = match self.processes.apply_capability(
                    ProcessCapOp::AuthorizeIrq {
                        domain: origin,
                        irq_slot: control.channel(),
                    },
                    platform,
                ) {
                    Ok(ProcessCapOutcome::AuthorizedIrq(line)) => line,
                    Ok(_) => unreachable!("AuthorizeIrq always yields AuthorizedIrq"),
                    Err(_) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                            platform,
                        )?;
                        return Ok(Some(ScheduleDecision::Unchanged(origin)));
                    }
                };

                match self.irqs.handle(IrqOrder::Wait {
                    domain: origin,
                    irq,
                }) {
                    Ok(IrqDirective::DeliverImmediately { irq }) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_delivery(
                                [u64::from(irq.raw()), 0, 0, 0, 0, 0],
                                CapTransfer::None,
                            ),
                            platform,
                        )?;
                        Ok(Some(ScheduleDecision::Unchanged(origin)))
                    }
                    Ok(IrqDirective::ParkWaiter { irq, unmask }) => {
                        if unmask {
                            platform
                                .apply(KernelIntent::UnmaskIrq(irq))
                                .map_err(IrqRouteFault::Platform)?;
                        }
                        let decision = self.transition(
                            origin,
                            TaskTransition::Block(BlockReason::IrqWait(irq)),
                            platform,
                        )?;
                        Ok(Some(decision))
                    }
                    Err(IrqRouteFault::AckRequired) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                            platform,
                        )?;
                        Ok(Some(ScheduleDecision::Unchanged(origin)))
                    }
                    Err(_) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                            platform,
                        )?;
                        Ok(Some(ScheduleDecision::Unchanged(origin)))
                    }
                    Ok(_) => {
                        unreachable!("IrqOrder::Wait only yields DeliverImmediately or ParkWaiter")
                    }
                }
            }
            IpcVerb::IrqAck => {
                let irq = match self.processes.apply_capability(
                    ProcessCapOp::AuthorizeIrq {
                        domain: origin,
                        irq_slot: control.channel(),
                    },
                    platform,
                ) {
                    Ok(ProcessCapOutcome::AuthorizedIrq(line)) => line,
                    Ok(_) => unreachable!("AuthorizeIrq always yields AuthorizedIrq"),
                    Err(_) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                            platform,
                        )?;
                        return Ok(Some(ScheduleDecision::Unchanged(origin)));
                    }
                };

                match self.irqs.handle(IrqOrder::Ack {
                    domain: origin,
                    irq,
                }) {
                    Ok(IrqDirective::Rearmed { irq }) => {
                        platform
                            .apply(KernelIntent::UnmaskIrq(irq))
                            .map_err(IrqRouteFault::Platform)?;
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_delivery(
                                [u64::from(irq.raw()), 0, 0, 0, 0, 0],
                                CapTransfer::None,
                            ),
                            platform,
                        )?;
                    }
                    Err(IrqRouteFault::NotAwaitingAck) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                            platform,
                        )?;
                    }
                    Err(_) => {
                        self.imbue(
                            origin,
                            SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                            platform,
                        )?;
                    }
                    Ok(_) => unreachable!("IrqOrder::Ack only yields Rearmed"),
                }
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            _ => Ok(None),
        }
    }

    /// Routes an asserted hardware [`IrqLine`] to its bound user-space driver if owned,
    /// masking + EOI'ing the interrupt chip to prevent level-triggered IRQ storms while `EL0` runs.
    pub fn deliver_hardware_irq<H: Platform>(
        &mut self,
        irq: IrqLine,
        active: DomainId,
        platform: &mut H,
    ) -> Result<HardwareIrqOutcome, IrqRouteFault> {
        match self.irqs.handle(IrqOrder::HardwareAssert { irq })? {
            IrqDirective::WakeWaiter { domain, irq } => {
                platform
                    .apply(KernelIntent::MaskIrq(irq))
                    .map_err(IrqRouteFault::Platform)?;
                platform
                    .apply(KernelIntent::AcknowledgeIrq(irq))
                    .map_err(IrqRouteFault::Platform)?;
                self.imbue(
                    domain,
                    SyscallPayload::ipc_delivery(
                        [u64::from(irq.raw()), 0, 0, 0, 0, 0],
                        CapTransfer::None,
                    ),
                    platform,
                )?;
                let decision = self.transition(domain, TaskTransition::Wake, platform)?;
                Ok(HardwareIrqOutcome::Delivered(decision))
            }
            IrqDirective::Latched { irq } => {
                platform
                    .apply(KernelIntent::MaskIrq(irq))
                    .map_err(IrqRouteFault::Platform)?;
                platform
                    .apply(KernelIntent::AcknowledgeIrq(irq))
                    .map_err(IrqRouteFault::Platform)?;
                Ok(HardwareIrqOutcome::Delivered(ScheduleDecision::Unchanged(
                    active,
                )))
            }
            IrqDirective::Unbound { irq } => Ok(HardwareIrqOutcome::Unbound(irq)),
            IrqDirective::DeliverImmediately { .. }
            | IrqDirective::ParkWaiter { .. }
            | IrqDirective::Rearmed { .. } => {
                unreachable!("IrqOrder::HardwareAssert only yields WakeWaiter, Latched, or Unbound")
            }
        }
    }

    /// Detaches all IRQ lines owned by `domain` and masks each line in hardware.
    pub fn purge_domain<H: Platform>(
        &mut self,
        domain: DomainId,
        platform: &mut H,
    ) -> Result<(), IrqRouteFault> {
        let purged = self.irqs.purge_domain(domain);
        for &irq in purged.lines() {
            platform
                .apply(KernelIntent::MaskIrq(irq))
                .map_err(IrqRouteFault::Platform)?;
        }
        Ok(())
    }
}

struct DriverDispatch<'a, R, B, Q> {
    processes: &'a mut R,
    endpoints: &'a mut B,
    irqs: &'a mut Q,
    active: &'a mut DomainId,
    forward_to_origin: bool,
}

impl<P: Platform, R: ProcessSpace, B: EndpointBank, Q: IrqLines> EventTarget<P>
    for DriverDispatch<'_, R, B, Q>
{
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        if *self.active == DomainId::KERNEL {
            return;
        }
        if let Some(decision) = DriverPortal::new(self.processes, self.irqs)
            .execute_driver_syscall(*self.active, payload, platform)
            .expect("failed to execute driver syscall in DriverReaction")
        {
            *self.active = decision.resulting_domain();
        } else {
            let decision = IpcPortal::new(self.processes, self.endpoints).handle_user_syscall(
                *self.active,
                payload,
                platform,
            );
            *self.active = decision.resulting_domain();
        }
    }

    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        match DriverPortal::new(self.processes, self.irqs)
            .deliver_hardware_irq(irq, *self.active, platform)
            .expect("failed to deliver hardware IRQ in DriverReaction")
        {
            HardwareIrqOutcome::Delivered(decision) => {
                *self.active = decision.resulting_domain();
                self.forward_to_origin = false;
            }
            HardwareIrqOutcome::Unbound(_) => {
                self.forward_to_origin = true;
            }
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, platform: &mut P) {
        let outcome = self
            .processes
            .advance(ProcessStep::ContainFault(fault), platform)
            .expect("failed to contain user fault in DriverReaction");
        if let AdvanceOutcome::FaultContained(contained) = outcome {
            let culprit = contained.culprit();
            self.endpoints.purge_domain(culprit);
            DriverPortal::new(self.processes, self.irqs)
                .purge_domain(culprit, platform)
                .expect("failed to mask IRQs of crashed driver");
            *self.active = contained.decision().resulting_domain();
        }
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        if let AdvanceOutcome::Scheduled(decision) = self
            .processes
            .advance(ProcessStep::Tick { delta_ns }, platform)
            .expect("failed to advance preemptive tick in DriverReaction")
        {
            *self.active = decision.resulting_domain();
        }
    }
}

/// Composable [`Reaction`] decorator uniting unified IPC syscalls, user-space `MmioCap` mapping,
/// storm-free `IrqCap` hardware interrupt delivery, preemptive scheduling, and crash containment.
pub struct DriverReaction<R, B, Q, Next> {
    processes: R,
    endpoints: B,
    irqs: Q,
    active: DomainId,
    origin: Next,
}

impl<R, B, Q, Next> DriverReaction<R, B, Q, Next> {
    /// Primary code-free constructor binding `processes`, `endpoints`, `irqs`, `active`, and `origin`.
    #[must_use]
    pub const fn with_active(
        processes: R,
        endpoints: B,
        irqs: Q,
        active: DomainId,
        origin: Next,
    ) -> Self {
        Self {
            processes,
            endpoints,
            irqs,
            active,
            origin,
        }
    }

    /// Secondary constructor starting in [`DomainId::KERNEL`].
    #[must_use]
    pub const fn new(processes: R, endpoints: B, irqs: Q, origin: Next) -> Self {
        Self::with_active(processes, endpoints, irqs, DomainId::KERNEL, origin)
    }

    /// Returns the currently active protection [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active
    }
}

impl<R: ProcessSpace, B: EndpointBank, Q: IrqLines, Next> DriverReaction<R, B, Q, Next> {
    /// Spawns a new isolated process via [`ProcessSpace::spawn`] and updates `active` if switched.
    pub fn spawn<H: Platform>(
        &mut self,
        blueprint: crate::ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        let decision = self.processes.spawn(blueprint, platform)?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }

    /// Applies a process virtual-memory operation (`AllocateAndMap`, `MapSlot`, `MapMmio`, etc.).
    pub fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.processes.apply_memory(domain, op, platform)
    }

    /// Applies a capability-table operation (`Grant`, `AuthorizeChannel`, `AuthorizeIrq`, `Transfer`).
    pub fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.processes.apply_capability(op, platform)
    }

    /// Transactionally binds hardware `irq` to `domain` and grants its [`IrqCap`].
    pub fn bind_driver_irq<H: Platform>(
        &mut self,
        domain: DomainId,
        irq: IrqLine,
        platform: &mut H,
    ) -> Result<crate::CapSlot, IrqRouteFault> {
        DriverPortal::new(&mut self.processes, &mut self.irqs)
            .bind_driver_irq(domain, irq, platform)
    }

    /// Revokes IPC `endpoint` and wakes all parked callers/receivers with [`IpcStatus::EndpointClosed`].
    pub fn revoke_session<H: Platform>(
        &mut self,
        endpoint: EndpointId,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        let decision = IpcPortal::new(&mut self.processes, &mut self.endpoints).revoke_session(
            endpoint,
            self.active,
            platform,
        )?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }

    /// Terminates `domain`, reclaims all pages/capabilities, masks its hardware IRQs, and scrubs IPC.
    pub fn terminate_process<H: Platform>(
        &mut self,
        domain: DomainId,
        reason: ExitReason,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IrqRouteFault> {
        DriverPortal::new(&mut self.processes, &mut self.irqs).purge_domain(domain, platform)?;
        self.endpoints.purge_domain(domain);
        let decision = DriverPortal::new(&mut self.processes, &mut self.irqs).transition(
            domain,
            TaskTransition::Terminate(reason),
            platform,
        )?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }
}

impl<R: ProcessSpace, B: EndpointBank, Q: IrqLines, Next: Reaction> Reaction
    for DriverReaction<R, B, Q, Next>
{
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        let mut dispatch = DriverDispatch {
            processes: &mut self.processes,
            endpoints: &mut self.endpoints,
            irqs: &mut self.irqs,
            active: &mut self.active,
            forward_to_origin: true,
        };
        event.deliver(&mut platform, &mut dispatch);
        if dispatch.forward_to_origin {
            self.origin.react(event, platform);
        }
    }
}

impl<R, B, Q, Next: TimeSource> TimeSource for DriverReaction<R, B, Q, Next> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

impl<R: ProcessDma, B, Q, Next> ProcessDma for DriverReaction<R, B, Q, Next> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: crate::CapSlot,
        page_slot: crate::CapSlot,
    ) -> Result<crate::FrameAddress, ProcessFault> {
        self.processes.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: crate::CapSlot,
        page_slot: crate::CapSlot,
    ) -> Result<crate::FrameAddress, ProcessFault> {
        self.processes.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.processes.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: crate::CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.processes.rebind_dma_stream(domain, dma_slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::captable::{MmioCap, SandboxProfile};
    use crate::console::FakeConsole;
    use crate::context::TaskBootstrap;
    use crate::domain::{CapSlot, FrameAddress, PageAccess};
    use crate::event::{AccessAttempt, FaultKind};
    use crate::frame::{ContiguousFramePool, FrameSpan};
    use crate::ipc::{RendezvousEndpointBank, SafeEndpointBank};
    use crate::ownership::OwnedPageSpace;
    use crate::platform::FakePlatform;
    use crate::process::{ProcessBlueprint, ProcessTable, SafeProcessSpace};
    use crate::quota::{CpuQuota, ProcessQuota, RamQuota};
    use crate::reaction::CoreReaction;
    use crate::schedule::{ProcessSpec, QuantumWindow, RoundRobinSchedule, SafeSchedule};
    use crate::timer::TimerQuantum;

    fn test_window() -> QuantumWindow {
        QuantumWindow::new(
            TimerQuantum::from_micros(50).unwrap(),
            TimerQuantum::from_millis(50).unwrap(),
        )
        .unwrap()
    }

    fn test_quota() -> ProcessQuota {
        ProcessQuota::new(
            TimerQuantum::from_millis(1).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(2).unwrap(),
                TimerQuantum::from_millis(10).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(8).unwrap(),
        )
        .unwrap()
    }

    fn driver_blueprint(domain: DomainId, profile: SandboxProfile) -> ProcessBlueprint {
        ProcessBlueprint::new(
            profile,
            8,
            ProcessSpec::new(
                TaskBootstrap::new(domain, 0x0040_0000, 0x0050_1000, 0).unwrap(),
                test_quota(),
            ),
        )
    }

    #[test]
    fn safe_sealed_counted_and_traced_irq_router_decorators_compose() {
        let mut safe = SafeIrqLines::new(64, 2, TableIrqLines::<4>::new());
        let mut sealed = SealedIrqLines::new(&mut safe as &mut dyn IrqLines);
        let mut log = FakeConsole::<1024>::new();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let uart_irq = IrqLine::new(33);

        {
            let mut counted = CountedIrqLines::new(&mut sealed as &mut dyn IrqLines);
            {
                let mut traced = TracedIrqLines::new(&mut counted as &mut dyn IrqLines, &mut log);

                // Out-of-range line rejected by BoundedIrqLines inside SafeIrqLines
                assert_eq!(
                    traced.bind(dom1, IrqLine::new(64)),
                    Err(IrqRouteFault::LineOutOfRange)
                );
                assert!(traced.bind(dom1, uart_irq).is_ok());
                assert_eq!(
                    traced.bind(dom2, uart_irq),
                    Err(IrqRouteFault::LineAlreadyBound)
                );
                assert!(traced.bind(dom2, IrqLine::new(34)).is_ok());
                // Quota ceiling = 2
                assert_eq!(
                    traced.bind(dom2, IrqLine::new(35)),
                    Err(IrqRouteFault::QuotaExceeded)
                );

                // First Wait unmasks hardware; HardwareAssert wakes waiter; Ack rearms
                assert_eq!(
                    traced.handle(IrqOrder::Wait {
                        domain: dom1,
                        irq: uart_irq
                    }),
                    Ok(IrqDirective::ParkWaiter {
                        irq: uart_irq,
                        unmask: true
                    })
                );
                assert_eq!(
                    traced.handle(IrqOrder::HardwareAssert { irq: uart_irq }),
                    Ok(IrqDirective::WakeWaiter {
                        domain: dom1,
                        irq: uart_irq
                    })
                );
                // Second Wait before Ack is rejected fail-fast
                assert_eq!(
                    traced.handle(IrqOrder::Wait {
                        domain: dom1,
                        irq: uart_irq
                    }),
                    Err(IrqRouteFault::AckRequired)
                );
                assert_eq!(
                    traced.handle(IrqOrder::Ack {
                        domain: dom1,
                        irq: uart_irq
                    }),
                    Ok(IrqDirective::Rearmed { irq: uart_irq })
                );

                // HardwareAssert while driver isn't waiting latches and delivers immediately on next Wait
                assert_eq!(
                    traced.handle(IrqOrder::HardwareAssert { irq: uart_irq }),
                    Ok(IrqDirective::Latched { irq: uart_irq })
                );
                assert_eq!(
                    traced.handle(IrqOrder::Wait {
                        domain: dom1,
                        irq: uart_irq
                    }),
                    Ok(IrqDirective::DeliverImmediately { irq: uart_irq })
                );

                let purged = traced.purge_domain(dom1);
                assert_eq!(purged.lines(), &[uart_irq]);
            }
            assert_eq!(counted.delivery_count(), 2);
            assert_eq!(counted.ack_count(), 1);
            assert_eq!(counted.purge_count(), 1);
        }

        sealed.seal();
        assert_eq!(
            sealed.bind(dom1, IrqLine::new(33)),
            Err(IrqRouteFault::RouterSealed)
        );
    }

    #[test]
    fn driver_reaction_maps_mmio_delivers_irq_and_masks_on_driver_crash() {
        let frames = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4100_0000).unwrap(),
            16,
        ));
        let space = OwnedPageSpace::<_, 16>::new(frames);
        let sched = SafeSchedule::new(
            8,
            4,
            test_window(),
            TimerQuantum::from_millis(2).unwrap(),
            RoundRobinSchedule::<4>::new(),
        );
        let procs = SafeProcessSpace::new(8, 4, ProcessTable::<_, _, 4, 8, 8>::new(sched, space));
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let irqs = FakeIrqLines::<4>::new();
        let mut reaction = DriverReaction::new(procs, endpoints, irqs, CoreReaction::new());
        let mut platform = FakePlatform::<8, 64>::new(
            "aarch64",
            "EL1",
            crate::capabilities::HardwareCapabilities::new(
                crate::capabilities::AsidSupport::Absent,
                crate::capabilities::IommuSupport::Absent,
                crate::capabilities::PacSupport::Absent,
            ),
        );

        let drv = DomainId::new(1);
        let app = DomainId::new(2);
        reaction
            .spawn(
                driver_blueprint(drv, SandboxProfile::MMIO_DRIVER),
                &mut platform,
            )
            .unwrap();
        reaction
            .spawn(
                driver_blueprint(app, SandboxProfile::APPLICATION),
                &mut platform,
            )
            .unwrap();

        // Grant MmioCap (PL011 at 0x0900_0000, 1 frame) and bind SPI 33 IrqCap to `drv`
        let uart_frame = FrameAddress::from_aligned(0x0900_0000).unwrap();
        let mmio_cap = MmioCap::new(FrameSpan::new(uart_frame, 1)).unwrap();
        let ProcessCapOutcome::Granted(mmio_slot) = reaction
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Mmio(mmio_cap),
                },
                &mut platform,
            )
            .unwrap()
        else {
            unreachable!()
        };
        let uart_irq = IrqLine::new(33);
        let irq_slot = reaction
            .bind_driver_irq(drv, uart_irq, &mut platform)
            .unwrap();

        // Application sandbox cannot be bound an IrqCap (rollback keeps router clean)
        assert!(reaction
            .bind_driver_irq(app, IrqLine::new(34), &mut platform)
            .is_err());

        // Driver maps MMIO page at 0x0070_0000 via MapMmio syscall
        let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::MapMmio,
                mmio_slot,
                [0, mmio_vpage.raw(), 0, 0, 0, 0],
                CapTransfer::None,
            )),
            &mut platform,
        );
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::MapPage {
                domain: drv,
                page: mmio_vpage,
                frame: uart_frame,
                access: PageAccess::DeviceMmio,
            }));

        // Out-of-bounds MMIO frame offset (1 on 1-frame aperture) is rejected cleanly
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::MapMmio,
                mmio_slot,
                [1, 0x0070_1000, 0, 0, 0, 0],
                CapTransfer::None,
            )),
            &mut platform,
        );
        assert_eq!(
            platform.recorded_intents().last(),
            Some(&KernelIntent::ImbueRegisters {
                domain: drv,
                payload: SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
            })
        );

        // Driver invokes IrqWait -> unmasks SPI 33 and parks `drv`, switching CPU to `app`
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqWait,
                irq_slot,
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::UnmaskIrq(uart_irq)));
        assert_eq!(reaction.active_domain(), app);

        // Hardware SPI 33 asserts -> masks + EOIs SPI 33, imbues 33 into `drv`, wakes `drv`
        reaction.react(KernelEvent::Interrupt(uart_irq), &mut platform);
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::MaskIrq(uart_irq)));
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::AcknowledgeIrq(uart_irq)));
        assert!(platform
            .recorded_intents()
            .contains(&KernelIntent::ImbueRegisters {
                domain: drv,
                payload: SyscallPayload::ipc_delivery([33, 0, 0, 0, 0, 0], CapTransfer::None),
            }));

        // Preemptive tick rotates back to `drv`, which invokes IrqAck -> unmasks SPI 33
        reaction.react(
            KernelEvent::TimerTick {
                delta_ns: 1_000_000,
            },
            &mut platform,
        );
        assert_eq!(reaction.active_domain(), drv);
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqAck,
                irq_slot,
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );
        assert_eq!(reaction.irqs.delivery_count(), 1);
        assert_eq!(reaction.irqs.ack_count(), 1);

        // Fault in `drv` contains crash, unmaps MMIO vpage, and masks SPI 33
        let before_crash = platform.recorded_intents().len();
        reaction.react(
            KernelEvent::PageFault(PageFaultRecord::new(
                0xdead_beef,
                AccessAttempt::Write,
                FaultKind::Unmapped,
            )),
            &mut platform,
        );
        let crash_intents = &platform.recorded_intents()[before_crash..];
        assert!(crash_intents.contains(&KernelIntent::UnmapPage {
            domain: drv,
            page: mmio_vpage,
        }));
        assert!(crash_intents.contains(&KernelIntent::MaskIrq(uart_irq)));
        assert_eq!(reaction.active_domain(), app);
        // Unbound IRQ after crash falls through to CoreReaction (EOI only)
        let unbound_irq = IrqLine::new(40);
        reaction.react(KernelEvent::Interrupt(unbound_irq), &mut platform);
        assert_eq!(
            platform.recorded_intents().last(),
            Some(&KernelIntent::AcknowledgeIrq(unbound_irq))
        );
        // Wrong capability slot (`CapSlot::new(7)`) rejected
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqWait,
                CapSlot::new(7),
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );
        assert_eq!(
            platform.recorded_intents().last(),
            Some(&KernelIntent::ImbueRegisters {
                domain: app,
                payload: SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
            })
        );
    }
}
