use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{IrqLine, MonotonicClock, SyscallPayload};
use crate::event::{EventTarget, KernelEvent, PageFaultRecord};
use crate::platform::{KernelIntent, Platform};
use crate::timer::TimerQuantum;

/// Cohesive domain reaction to a single normalized [`KernelEvent`].
///
/// Replaces monolithic `match` statements inside `ActiveMicrokernel::step` with small,
/// composable *Elegant Objects* decorators ([`ClockedReaction`], [`AcknowledgedIrqReaction`],
/// [`LoggedFaultReaction`], [`TracedReaction`], [`CountedReaction`]) and the
/// [`CoreReaction`] envelope.
pub trait Reaction {
    /// Reacts to `event` against `platform`.
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform);
}

impl<R: Reaction + ?Sized> Reaction for &mut R {
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform) {
        (**self).react(event, platform);
    }
}

/// Monotonic time projection propagated transparently across [`Reaction`] decorators.
pub trait TimeSource {
    /// Returns the accumulated [`MonotonicClock`] reading.
    fn uptime(&self) -> MonotonicClock;
}

impl<T: TimeSource + ?Sized> TimeSource for &T {
    fn uptime(&self) -> MonotonicClock {
        (**self).uptime()
    }
}

impl<T: TimeSource + ?Sized> TimeSource for &mut T {
    fn uptime(&self) -> MonotonicClock {
        (**self).uptime()
    }
}

/// Base leaf [`Reaction`] absorbing unhandled events while holding a baseline [`MonotonicClock`].
#[derive(Clone, Copy, Debug, Default)]
pub struct IdleReaction {
    baseline: MonotonicClock,
}

impl IdleReaction {
    /// Primary code-free constructor binding `baseline`.
    pub const fn with_baseline(baseline: MonotonicClock) -> Self {
        Self { baseline }
    }

    /// Secondary constructor starting at [`MonotonicClock::ZERO`].
    pub const fn new() -> Self {
        Self::with_baseline(MonotonicClock::ZERO)
    }
}

impl Reaction for IdleReaction {
    fn react(&mut self, _event: KernelEvent, _platform: &mut dyn Platform) {}
}

impl TimeSource for IdleReaction {
    fn uptime(&self) -> MonotonicClock {
        self.baseline
    }
}

struct ClockAdvance<'a>(&'a mut MonotonicClock);

impl<P: Platform> EventTarget<P> for ClockAdvance<'_> {
    fn on_timer_tick(&mut self, delta_ns: u64, _platform: &mut P) {
        self.0.advance(delta_ns);
    }
}

/// Decorator advancing an encapsulated [`MonotonicClock`] on [`KernelEvent::TimerTick`].
pub struct ClockedReaction<R> {
    clock: MonotonicClock,
    origin: R,
}

impl<R> ClockedReaction<R> {
    /// Primary code-free constructor binding an initial `clock` and `origin`.
    pub const fn with_clock(clock: MonotonicClock, origin: R) -> Self {
        Self { clock, origin }
    }

    /// Secondary constructor starting at [`MonotonicClock::ZERO`].
    pub const fn new(origin: R) -> Self {
        Self::with_clock(MonotonicClock::ZERO, origin)
    }
}

impl<R: Reaction> Reaction for ClockedReaction<R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        event.deliver(&mut platform, &mut ClockAdvance(&mut self.clock));
        self.origin.react(event, platform);
    }
}

impl<R> TimeSource for ClockedReaction<R> {
    fn uptime(&self) -> MonotonicClock {
        self.clock
    }
}

struct IrqAcknowledgement<'a>(&'a mut usize);

impl<P: Platform> EventTarget<P> for IrqAcknowledgement<'_> {
    fn on_interrupt(&mut self, irq: IrqLine, platform: &mut P) {
        platform
            .apply(KernelIntent::AcknowledgeIrq(irq))
            .expect("failed to acknowledge hardware IRQ");
        *self.0 = self.0.saturating_add(1);
    }
}

/// Decorator issuing [`KernelIntent::AcknowledgeIrq`] whenever [`KernelEvent::Interrupt`] arrives.
pub struct AcknowledgedIrqReaction<R> {
    acknowledged: usize,
    origin: R,
}

impl<R> AcknowledgedIrqReaction<R> {
    const fn with_count(acknowledged: usize, origin: R) -> Self {
        Self {
            acknowledged,
            origin,
        }
    }

    /// Secondary constructor wrapping `origin` with automatic hardware EOI acknowledgement.
    pub const fn new(origin: R) -> Self {
        Self::with_count(0, origin)
    }

    /// Returns the total count of hardware interrupts acknowledged so far.
    #[must_use]
    pub const fn acknowledged_count(&self) -> usize {
        self.acknowledged
    }
}

impl<R: Reaction> Reaction for AcknowledgedIrqReaction<R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        event.deliver(
            &mut platform,
            &mut IrqAcknowledgement(&mut self.acknowledged),
        );
        self.origin.react(event, platform);
    }
}

impl<R: TimeSource> TimeSource for AcknowledgedIrqReaction<R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

struct FaultReport<'a, C>(&'a mut C);

impl<P: Platform, C: Console> EventTarget<P> for FaultReport<'_, C> {
    fn on_page_fault(&mut self, fault: PageFaultRecord, _platform: &mut P) {
        Scribe::new(TaggedConsole::new(&mut *self.0, "[FAULT] "))
            .inscribe_line(format_args!("{fault}"));
    }
}

/// Diagnostic decorator logging synchronous MMU [`KernelEvent::PageFault`] traps onto `console`.
pub struct LoggedFaultReaction<C, R> {
    console: C,
    origin: R,
}

impl<C, R> LoggedFaultReaction<C, R> {
    /// Wraps `origin` so every page fault is inscribed onto `console` with a `[FAULT]` prefix.
    pub const fn new(console: C, origin: R) -> Self {
        Self { console, origin }
    }
}

impl<C: Console, R: Reaction> Reaction for LoggedFaultReaction<C, R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        event.deliver(&mut platform, &mut FaultReport(&mut self.console));
        self.origin.react(event, platform);
    }
}

impl<C, R: TimeSource> TimeSource for LoggedFaultReaction<C, R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

struct ActiveEventTrace<'a, C> {
    console: &'a mut C,
    event: KernelEvent,
}

impl<C: Console> ActiveEventTrace<'_, C> {
    fn record(&mut self) {
        Scribe::new(TaggedConsole::new(&mut *self.console, "[EVENT] "))
            .inscribe_line(format_args!("{}", self.event));
    }
}

impl<P: Platform, C: Console> EventTarget<P> for ActiveEventTrace<'_, C> {
    fn on_syscall(&mut self, _payload: SyscallPayload, _platform: &mut P) {
        self.record();
    }

    fn on_page_fault(&mut self, _fault: PageFaultRecord, _platform: &mut P) {
        self.record();
    }

    fn on_interrupt(&mut self, _irq: IrqLine, _platform: &mut P) {
        self.record();
    }

    fn on_timer_tick(&mut self, _delta_ns: u64, _platform: &mut P) {
        self.record();
    }
}

/// Diagnostic decorator logging all non-idle [`KernelEvent`]s onto `console`.
pub struct TracedReaction<C, R> {
    console: C,
    origin: R,
}

impl<C, R> TracedReaction<C, R> {
    /// Wraps `origin` so non-idle architectural events are recorded onto `console`.
    pub const fn new(console: C, origin: R) -> Self {
        Self { console, origin }
    }
}

impl<C: Console, R: Reaction> Reaction for TracedReaction<C, R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        event.deliver(
            &mut platform,
            &mut ActiveEventTrace {
                console: &mut self.console,
                event,
            },
        );
        self.origin.react(event, platform);
    }
}

impl<C, R: TimeSource> TimeSource for TracedReaction<C, R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

struct TrapTally<'a>(&'a mut usize);

impl TrapTally<'_> {
    fn bump(&mut self) {
        *self.0 = self.0.saturating_add(1);
    }
}

impl<P: Platform> EventTarget<P> for TrapTally<'_> {
    fn on_syscall(&mut self, _payload: SyscallPayload, _platform: &mut P) {
        self.bump();
    }

    fn on_page_fault(&mut self, _fault: PageFaultRecord, _platform: &mut P) {
        self.bump();
    }

    fn on_interrupt(&mut self, _irq: IrqLine, _platform: &mut P) {
        self.bump();
    }

    fn on_timer_tick(&mut self, _delta_ns: u64, _platform: &mut P) {
        self.bump();
    }
}

/// Decorator tallying non-idle architectural events (`Syscall`, `PageFault`, `Interrupt`, `TimerTick`).
pub struct CountedReaction<'a, R> {
    tally: &'a mut usize,
    origin: R,
}

impl<'a, R> CountedReaction<'a, R> {
    /// Wraps `origin` so every non-idle [`KernelEvent`] increments `tally`.
    pub const fn new(tally: &'a mut usize, origin: R) -> Self {
        Self { tally, origin }
    }
}

impl<R: Reaction> Reaction for CountedReaction<'_, R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        event.deliver(&mut platform, &mut TrapTally(self.tally));
        self.origin.react(event, platform);
    }
}

impl<R: TimeSource> TimeSource for CountedReaction<'_, R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

struct ClampedTickEvent {
    ceiling: TimerQuantum,
    normalized: KernelEvent,
}

impl<P: Platform> EventTarget<P> for ClampedTickEvent {
    fn on_timer_tick(&mut self, delta_ns: u64, _platform: &mut P) {
        self.normalized = KernelEvent::TimerTick {
            delta_ns: delta_ns.min(self.ceiling.nanos().get()),
        };
    }
}

/// [`Reaction`] decorator bounding single-event [`KernelEvent::TimerTick`] increments to `ceiling`.
///
/// Uses [`KernelEvent::deliver`] (*Tell, Don't Ask*) without external `match` branching.
pub struct ClampedTickReaction<R> {
    ceiling: TimerQuantum,
    origin: R,
}

impl<R> ClampedTickReaction<R> {
    /// Code-free constructor capping `TimerTick` deltas forwarded into `origin` at `ceiling`.
    pub const fn new(ceiling: TimerQuantum, origin: R) -> Self {
        Self { ceiling, origin }
    }
}

impl<R: Reaction> Reaction for ClampedTickReaction<R> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        let mut filter = ClampedTickEvent {
            ceiling: self.ceiling,
            normalized: event,
        };
        event.deliver(&mut platform, &mut filter);
        self.origin.react(filter.normalized, platform);
    }
}

impl<R: TimeSource> TimeSource for ClampedTickReaction<R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

/// [`Reaction`] decorator inscribing periodic `[TIME ]` heartbeat milestones onto `console`
/// whenever the inner [`TimeSource`] crosses multiples of `interval`.
pub struct HeartbeatReaction<C, R> {
    interval: TimerQuantum,
    next_milestone: MonotonicClock,
    console: C,
    origin: R,
}

impl<C, R> HeartbeatReaction<C, R> {
    const fn with_milestone(
        interval: TimerQuantum,
        next_milestone: MonotonicClock,
        console: C,
        origin: R,
    ) -> Self {
        Self {
            interval,
            next_milestone,
            console,
            origin,
        }
    }

    /// Secondary code-free constructor scheduling the first `[TIME ]` milestone at `interval`.
    pub const fn new(interval: TimerQuantum, console: C, origin: R) -> Self {
        Self::with_milestone(
            interval,
            MonotonicClock::from_nanos(interval.nanos().get()),
            console,
            origin,
        )
    }
}

impl<C: Console, R: Reaction + TimeSource> Reaction for HeartbeatReaction<C, R> {
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform) {
        self.origin.react(event, platform);
        let now = self.origin.uptime();
        if now.has_reached(self.next_milestone) {
            Scribe::new(TaggedConsole::new(&mut self.console, "[TIME ] "))
                .inscribe_line(format_args!("Heartbeat: uptime={now}"));
            let step = self.interval.nanos().get();
            let passed = now.elapsed_since(self.next_milestone);
            let jumps = (passed / step).saturating_add(1);
            self.next_milestone.advance(jumps.saturating_mul(step));
        }
    }
}

impl<C, R: TimeSource> TimeSource for HeartbeatReaction<C, R> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

/// Envelope encapsulating the standard `badger-core` event pipeline
/// (`AcknowledgedIrqReaction` + `ClockedReaction` + `IdleReaction`).
pub struct CoreReaction {
    inner: AcknowledgedIrqReaction<ClockedReaction<IdleReaction>>,
}

impl CoreReaction {
    const fn from_inner(inner: AcknowledgedIrqReaction<ClockedReaction<IdleReaction>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor creating the default microkernel event reaction envelope.
    pub const fn new() -> Self {
        Self::from_inner(AcknowledgedIrqReaction::new(ClockedReaction::new(
            IdleReaction::new(),
        )))
    }
}

impl Default for CoreReaction {
    fn default() -> Self {
        Self::new()
    }
}

impl Reaction for CoreReaction {
    fn react(&mut self, event: KernelEvent, platform: &mut dyn Platform) {
        self.inner.react(event, platform);
    }
}

impl TimeSource for CoreReaction {
    fn uptime(&self) -> MonotonicClock {
        self.inner.uptime()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::console::FakeConsole;
    use crate::event::{AccessAttempt, FaultKind};
    use crate::platform::FakePlatform;

    #[test]
    fn composed_reaction_decorators_log_faults_trace_events_ack_irqs_and_track_time() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<4, 4>::new("fake64", "EL1", caps);
        let mut fault_log = FakeConsole::<128>::new();
        let mut event_log = FakeConsole::<256>::new();
        let mut non_idle_events = 0;

        {
            let mut core_reaction = CoreReaction::new();
            {
                let mut logged = LoggedFaultReaction::new(
                    &mut fault_log,
                    &mut core_reaction as &mut dyn Reaction,
                );
                let mut traced =
                    TracedReaction::new(&mut event_log, &mut logged as &mut dyn Reaction);
                let mut reaction =
                    CountedReaction::new(&mut non_idle_events, &mut traced as &mut dyn Reaction);

                reaction.react(KernelEvent::IdleWake, &mut platform);
                reaction.react(KernelEvent::TimerTick { delta_ns: 500_000 }, &mut platform);
                reaction.react(KernelEvent::Interrupt(IrqLine::new(33)), &mut platform);
                reaction.react(
                    KernelEvent::PageFault(PageFaultRecord::new(
                        0xdead_0000,
                        AccessAttempt::Write,
                        FaultKind::PermissionDenied,
                    )),
                    &mut platform,
                );
            }

            assert_eq!(core_reaction.uptime().nanos(), 500_000);
        }

        assert_eq!(non_idle_events, 3);
        assert_eq!(
            platform.recorded_intents(),
            &[KernelIntent::AcknowledgeIrq(IrqLine::new(33))]
        );
        assert_eq!(
            fault_log.text().unwrap(),
            "[FAULT] addr=0x00000000dead0000 attempt=write kind=permission-denied\n"
        );
        let traced = event_log.text().unwrap();
        assert!(!traced.contains("IdleWake"));
        assert!(traced.contains("[EVENT] TimerTick(500000ns)\n"));
        assert!(traced.contains("[EVENT] Interrupt(33)\n"));
        assert!(traced.contains("[EVENT] PageFault(addr=0x00000000dead0000"));
    }

    #[test]
    fn clamped_tick_and_heartbeat_reactions_bound_spikes_and_report_milestones() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<4, 4>::new("fake64", "EL1", caps);
        let mut beat_log = FakeConsole::<256>::new();

        let cap = TimerQuantum::from_millis(20).unwrap();
        let interval = TimerQuantum::from_millis(25).unwrap();

        {
            let mut reaction = ClampedTickReaction::new(
                cap,
                HeartbeatReaction::new(interval, &mut beat_log, CoreReaction::new()),
            );

            // 10 ms -> below 25 ms threshold, no heartbeat yet:
            reaction.react(
                KernelEvent::TimerTick {
                    delta_ns: 10_000_000,
                },
                &mut platform,
            );
            assert_eq!(reaction.uptime().nanos(), 10_000_000);

            // 100 ms spike -> clamped to 20 ms -> uptime = 30 ms -> crosses 25 ms milestone!
            reaction.react(
                KernelEvent::TimerTick {
                    delta_ns: 100_000_000,
                },
                &mut platform,
            );
            assert_eq!(reaction.uptime().nanos(), 30_000_000);

            // Next 15 ms -> uptime = 45 ms (< 50 ms next milestone):
            reaction.react(
                KernelEvent::TimerTick {
                    delta_ns: 15_000_000,
                },
                &mut platform,
            );
            assert_eq!(reaction.uptime().nanos(), 45_000_000);
        }

        assert_eq!(
            beat_log.text().unwrap(),
            "[TIME ] Heartbeat: uptime=30000000ns\n"
        );
    }
}
