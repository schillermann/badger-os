use core::fmt;
use core::num::NonZeroU64;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{IrqLine, MonotonicClock};
use crate::event::{EventSource, KernelEvent};
use crate::irq::IrqChip;

const NANOS_PER_SEC: u128 = 1_000_000_000;

/// Non-zero hardware counter oscillator frequency in Hertz (`CNTFRQ_EL0` / `timebase-frequency`).
///
/// Wrapping [`NonZeroU64`] makes division-by-zero unrepresentable at compile time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CounterFrequency {
    hz: NonZeroU64,
}

impl CounterFrequency {
    /// Primary code-free constructor binding a guaranteed non-zero Hertz value.
    #[must_use]
    pub const fn from_nonzero(hz: NonZeroU64) -> Self {
        Self { hz }
    }

    /// Constructs a [`CounterFrequency`] if and only if `raw_hz > 0`.
    #[must_use]
    pub const fn new(raw_hz: u64) -> Option<Self> {
        match NonZeroU64::new(raw_hz) {
            Some(hz) => Some(Self::from_nonzero(hz)),
            None => None,
        }
    }

    /// Converts `ticks` elapsed hardware cycles into nanoseconds without `u64` overflow,
    /// saturating cleanly at [`u64::MAX`].
    #[must_use]
    pub const fn elapsed_nanos(self, ticks: u64) -> u64 {
        let scaled = (ticks as u128).saturating_mul(NANOS_PER_SEC) / (self.hz.get() as u128);
        if scaled > (u64::MAX as u128) {
            u64::MAX
        } else {
            scaled as u64
        }
    }

    /// Converts a positive [`TimerQuantum`] into ceiling hardware counter ticks (`>= 1`).
    ///
    /// Rounding up guarantees that sub-cycle quanta never arm a zero-tick livelock.
    #[must_use]
    pub const fn ticks_for(self, quantum: TimerQuantum) -> NonZeroU64 {
        let product = (quantum.nanos().get() as u128).saturating_mul(self.hz.get() as u128);
        let rounded = product.saturating_add(NANOS_PER_SEC - 1) / NANOS_PER_SEC;
        let raw = if rounded > (u64::MAX as u128) {
            u64::MAX
        } else {
            rounded as u64
        };
        match NonZeroU64::new(raw) {
            Some(nz) => nz,
            None => NonZeroU64::MIN,
        }
    }
}

impl fmt::Display for CounterFrequency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} Hz", self.hz.get())
    }
}

/// Strictly positive timer interval or scheduling tick quantum in nanoseconds.
///
/// Zero-duration timer intervals are unrepresentable in the type system.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimerQuantum {
    nanos: NonZeroU64,
}

impl TimerQuantum {
    /// Primary code-free constructor wrapping a non-zero nanosecond duration.
    #[must_use]
    pub const fn from_nonzero_nanos(nanos: NonZeroU64) -> Self {
        Self { nanos }
    }

    /// Constructs a [`TimerQuantum`] from `nanos` if and only if `nanos > 0`.
    #[must_use]
    pub const fn from_nanos(nanos: u64) -> Option<Self> {
        match NonZeroU64::new(nanos) {
            Some(nz) => Some(Self::from_nonzero_nanos(nz)),
            None => None,
        }
    }

    /// Constructs a [`TimerQuantum`] from `micros` microseconds (`micros * 1_000` ns).
    #[must_use]
    pub const fn from_micros(micros: u64) -> Option<Self> {
        match micros.checked_mul(1_000) {
            Some(ns) => Self::from_nanos(ns),
            None => None,
        }
    }

    /// Constructs a [`TimerQuantum`] from `millis` milliseconds (`millis * 1_000_000` ns).
    #[must_use]
    pub const fn from_millis(millis: u64) -> Option<Self> {
        match millis.checked_mul(1_000_000) {
            Some(ns) => Self::from_nanos(ns),
            None => None,
        }
    }

    /// Constructs a periodic [`TimerQuantum`] from a tick rate in Hertz (`1_000_000_000 / hz`).
    #[must_use]
    pub const fn from_hz(hz: u64) -> Option<Self> {
        match 1_000_000_000_u64.checked_div(hz) {
            Some(ns) => Self::from_nanos(ns),
            None => None,
        }
    }

    /// Returns the non-zero duration in nanoseconds.
    #[must_use]
    pub const fn nanos(self) -> NonZeroU64 {
        self.nanos
    }

    /// Returns `true` when `self` lies inclusively within `[min, max]`.
    #[must_use]
    pub const fn within(self, min: Self, max: Self) -> bool {
        self.nanos.get() >= min.nanos.get() && self.nanos.get() <= max.nanos.get()
    }

    /// Clamps `self` into the inclusive interval `[min, max]`.
    #[must_use]
    pub const fn clamp(self, min: Self, max: Self) -> Self {
        if self.nanos.get() < min.nanos.get() {
            min
        } else if self.nanos.get() > max.nanos.get() {
            max
        } else {
            self
        }
    }
}

impl fmt::Display for TimerQuantum {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ns", self.nanos.get())
    }
}

/// Drift-free telescoping hardware counter-to-nanosecond clock converter.
///
/// By computing total elapsed nanoseconds from `boot_ticks` via 128-bit arithmetic and
/// emitting incremental differences (`total_ns - settled_ns`), fractional sub-nanosecond
/// remainders on frequencies such as `54 MHz` or `19.2 MHz` never accumulate long-term drift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterClock {
    frequency: CounterFrequency,
    boot_ticks: u64,
    settled_ns: u64,
}

impl CounterClock {
    const fn with_settled(frequency: CounterFrequency, boot_ticks: u64, settled_ns: u64) -> Self {
        Self {
            frequency,
            boot_ticks,
            settled_ns,
        }
    }

    /// Secondary code-free constructor anchoring the counter baseline at `boot_ticks`.
    #[must_use]
    pub const fn new(frequency: CounterFrequency, boot_ticks: u64) -> Self {
        Self::with_settled(frequency, boot_ticks, 0)
    }

    /// Advances the clock to `current_ticks` and returns the monotonic `delta_ns` increment.
    pub fn advance_to(&mut self, current_ticks: u64) -> u64 {
        let elapsed_ticks = current_ticks.saturating_sub(self.boot_ticks);
        let total_ns = self.frequency.elapsed_nanos(elapsed_ticks);
        let delta_ns = total_ns.saturating_sub(self.settled_ns);
        if total_ns > self.settled_ns {
            self.settled_ns = total_ns;
        }
        delta_ns
    }

    /// Converts `quantum` into ceiling hardware counter ticks using the bound [`CounterFrequency`].
    #[must_use]
    pub const fn ticks_for(self, quantum: TimerQuantum) -> NonZeroU64 {
        self.frequency.ticks_for(quantum)
    }

    /// Returns the underlying oscillator [`CounterFrequency`].
    #[must_use]
    pub const fn frequency(self) -> CounterFrequency {
        self.frequency
    }

    /// Returns the total settled [`MonotonicClock`] reading accumulated since `boot_ticks`.
    #[must_use]
    pub const fn settled_uptime(self) -> MonotonicClock {
        MonotonicClock::from_nanos(self.settled_ns)
    }
}

/// Phase-locked hardware comparator deadline state eliminating temporal coupling between
/// `step_ticks` and `next_deadline`.
///
/// Advances deadlines in O(1) multiples of `step_ticks` past the current counter reading so
/// neither interrupt jitter nor prolonged VM/debugger stalls accumulate phase drift or
/// trigger back-to-back catch-up interrupt storms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComparatorSchedule {
    /// Comparator is masked and holds no active deadline.
    Disarmed,
    /// Comparator is armed on a regular `step_ticks` grid anchored at `next_deadline`.
    Armed {
        step_ticks: NonZeroU64,
        next_deadline: u64,
    },
}

impl ComparatorSchedule {
    /// Schedules the first comparator deadline `step_ticks` ahead of `now_ticks`, returning
    /// `(Self::Armed { .. }, first_deadline)`.
    #[must_use]
    pub const fn arm_from(now_ticks: u64, step_ticks: NonZeroU64) -> (Self, u64) {
        let next_deadline = now_ticks.wrapping_add(step_ticks.get());
        (
            Self::Armed {
                step_ticks,
                next_deadline,
            },
            next_deadline,
        )
    }

    /// Advances an armed deadline in O(1) multiples of `step_ticks` strictly past `now_ticks`,
    /// returning `Some(new_deadline)` or `None` when [`Self::Disarmed`].
    pub fn advance_past(&mut self, now_ticks: u64) -> Option<u64> {
        match *self {
            Self::Disarmed => None,
            Self::Armed {
                step_ticks,
                next_deadline,
            } => {
                let step = step_ticks.get();
                let behind = now_ticks.saturating_sub(next_deadline);
                let missed_steps = (behind / step).saturating_add(1);
                let advanced = next_deadline.wrapping_add(missed_steps.saturating_mul(step));
                *self = Self::Armed {
                    step_ticks,
                    next_deadline: advanced,
                };
                Some(advanced)
            }
        }
    }
}

/// Failure reason returned by a [`Timer`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerFault {
    /// Requested [`TimerQuantum`] violates the timer's configured `[min, max]` bounds.
    QuantumOutOfRange,
    /// Attempted an operation requiring an armed comparator while disarmed.
    NotArmed,
    /// Hardware counter or comparator failed to advance.
    CounterStalled,
}

/// Hardware timer comparator contract (`ARM Generic Timer`, `CLINT/Sstc`, [`FakeTimer`]).
///
/// Named as a concrete hardware noun (`Timer` rather than `-er`) with strictly 4 methods
/// (`< 5` per *Elegant Objects* §3.1). Composes cleanly with [`BoundedQuantumTimer`],
/// [`DisciplinedTimer`], [`ClampedDeltaTimer`], [`CountedTimer`], and [`TracedTimer`]
/// decorators as well as the [`SafeTimer`] envelope and [`TimerIrqEventSource`].
pub trait Timer {
    /// Returns the hardware [`IrqLine`] asserted when this timer's comparator fires.
    fn irq_line(&self) -> IrqLine;

    /// Arms periodic tick generation at `quantum` intervals.
    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault>;

    /// Masks and disarms hardware timer interrupt generation.
    fn disarm(&mut self) -> Result<(), TimerFault>;

    /// Services an asserted timer interrupt, advances the comparator past the current counter
    /// to de-assert level-triggered status, and returns elapsed `delta_ns` since the last tick.
    fn harvest_tick(&mut self) -> Option<u64>;
}

impl<T: Timer + ?Sized> Timer for &mut T {
    fn irq_line(&self) -> IrqLine {
        (**self).irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        (**self).arm(quantum)
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        (**self).disarm()
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        (**self).harvest_tick()
    }
}

/// Structural arming state tracked inside [`DisciplinedTimer`] and [`FakeTimer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmState {
    /// Comparator is masked and inactive.
    Disarmed,
    /// Comparator is actively generating ticks at the given [`TimerQuantum`].
    Armed(TimerQuantum),
}

/// Decorator rejecting any [`TimerQuantum`] outside `[min, max]` before touching `origin`.
pub struct BoundedQuantumTimer<T> {
    min: TimerQuantum,
    max: TimerQuantum,
    origin: T,
}

impl<T> BoundedQuantumTimer<T> {
    /// Code-free primary constructor enforcing `quantum.within(min, max)` around `origin`.
    pub const fn new(min: TimerQuantum, max: TimerQuantum, origin: T) -> Self {
        Self { min, max, origin }
    }
}

impl<T: Timer> Timer for BoundedQuantumTimer<T> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        if !quantum.within(self.min, self.max) {
            return Err(TimerFault::QuantumOutOfRange);
        }
        self.origin.arm(quantum)
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.origin.disarm()
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        self.origin.harvest_tick()
    }
}

/// Decorator enforcing strict arm-before-harvest state discipline around `origin`.
///
/// Suppresses hardware comparator polling while [`ArmState::Disarmed`] and makes repeated
/// [`Timer::disarm`] calls idempotent without redundant register writes.
pub struct DisciplinedTimer<T> {
    state: ArmState,
    origin: T,
}

impl<T> DisciplinedTimer<T> {
    /// Primary code-free constructor binding an explicit [`ArmState`] and `origin`.
    pub const fn with_state(state: ArmState, origin: T) -> Self {
        Self { state, origin }
    }

    /// Secondary constructor wrapping `origin` starting in [`ArmState::Disarmed`].
    pub const fn new(origin: T) -> Self {
        Self::with_state(ArmState::Disarmed, origin)
    }
}

impl<T: Timer> Timer for DisciplinedTimer<T> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        self.origin.arm(quantum)?;
        self.state = ArmState::Armed(quantum);
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        if self.state == ArmState::Disarmed {
            return Ok(());
        }
        self.origin.disarm()?;
        self.state = ArmState::Disarmed;
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        match self.state {
            ArmState::Disarmed => None,
            ArmState::Armed(_) => self.origin.harvest_tick(),
        }
    }
}

/// Decorator eliding redundant [`Timer::arm`] calls when the requested [`TimerQuantum`]
/// matches the already-active periodic quantum.
///
/// Mirrors [`crate::AsidElidedMmu`]: prevents repeated same-quantum `ArmTimer` intents from
/// continually pushing the hardware comparator deadline forward and starving ticks.
pub struct ElidedArmTimer<T> {
    state: ArmState,
    origin: T,
}

impl<T> ElidedArmTimer<T> {
    /// Primary code-free constructor binding `state` and `origin`.
    pub const fn with_state(state: ArmState, origin: T) -> Self {
        Self { state, origin }
    }

    /// Secondary constructor starting in [`ArmState::Disarmed`].
    pub const fn new(origin: T) -> Self {
        Self::with_state(ArmState::Disarmed, origin)
    }
}

impl<T: Timer> Timer for ElidedArmTimer<T> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        if self.state == ArmState::Armed(quantum) {
            return Ok(());
        }
        self.origin.arm(quantum)?;
        self.state = ArmState::Armed(quantum);
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.origin.disarm()?;
        self.state = ArmState::Disarmed;
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        self.origin.harvest_tick()
    }
}

/// Decorator capping each harvested `delta_ns` to `max_delta` so prolonged VM/debugger pauses
/// cannot inject multi-hour single-tick bursts into upper-layer scheduling logic.
pub struct ClampedDeltaTimer<T> {
    max_delta: TimerQuantum,
    origin: T,
}

impl<T> ClampedDeltaTimer<T> {
    /// Code-free constructor capping harvested tick deltas at `max_delta`.
    pub const fn new(max_delta: TimerQuantum, origin: T) -> Self {
        Self { max_delta, origin }
    }
}

impl<T: Timer> Timer for ClampedDeltaTimer<T> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        self.origin.arm(quantum)
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.origin.disarm()
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        let raw = self.origin.harvest_tick()?;
        Some(raw.min(self.max_delta.nanos().get()))
    }
}

/// Decorator tallying every harvested hardware tick into an external `tally` counter.
pub struct CountedTimer<'a, T> {
    tally: &'a mut u64,
    origin: T,
}

impl<'a, T> CountedTimer<'a, T> {
    /// Code-free constructor incrementing `tally` whenever `origin.harvest_tick()` yields `Some`.
    pub const fn new(tally: &'a mut u64, origin: T) -> Self {
        Self { tally, origin }
    }
}

impl<T: Timer> Timer for CountedTimer<'_, T> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        self.origin.arm(quantum)
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.origin.disarm()
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        let delta = self.origin.harvest_tick()?;
        *self.tally = self.tally.saturating_add(1);
        Some(delta)
    }
}

/// Diagnostic [`Timer`] decorator logging `arm`, `disarm`, and `harvest_tick` onto `console`.
pub struct TracedTimer<T, C> {
    origin: T,
    console: C,
}

impl<T, C> TracedTimer<T, C> {
    /// Code-free constructor wrapping `origin` with `[TIMER]` logs onto `console`.
    pub const fn new(origin: T, console: C) -> Self {
        Self { origin, console }
    }
}

impl<T: Timer, C: Console> Timer for TracedTimer<T, C> {
    fn irq_line(&self) -> IrqLine {
        self.origin.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        let outcome = self.origin.arm(quantum);
        Scribe::new(TaggedConsole::new(&mut self.console, "[TIMER] "))
            .inscribe_line(format_args!("arm({quantum}) -> {outcome:?}"));
        outcome
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        let outcome = self.origin.disarm();
        Scribe::new(TaggedConsole::new(&mut self.console, "[TIMER] "))
            .inscribe_line(format_args!("disarm() -> {outcome:?}"));
        outcome
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        let harvested = self.origin.harvest_tick();
        if let Some(delta_ns) = harvested {
            Scribe::new(TaggedConsole::new(&mut self.console, "[TIMER] "))
                .inscribe_line(format_args!("tick -> {delta_ns}ns"));
        }
        harvested
    }
}

/// Envelope combining [`DisciplinedTimer`], [`ElidedArmTimer`], and [`BoundedQuantumTimer`] around `T`.
pub struct SafeTimer<T> {
    inner: DisciplinedTimer<ElidedArmTimer<BoundedQuantumTimer<T>>>,
}

impl<T> SafeTimer<T> {
    const fn from_inner(inner: DisciplinedTimer<ElidedArmTimer<BoundedQuantumTimer<T>>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor guarding `raw` with `[min, max]` quantum bounds, redundant-arm
    /// elision, and arming discipline.
    pub const fn new(min: TimerQuantum, max: TimerQuantum, raw: T) -> Self {
        Self::from_inner(DisciplinedTimer::new(ElidedArmTimer::new(
            BoundedQuantumTimer::new(min, max, raw),
        )))
    }
}

impl<T: Timer> Timer for SafeTimer<T> {
    fn irq_line(&self) -> IrqLine {
        self.inner.irq_line()
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        self.inner.arm(quantum)
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.inner.disarm()
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        self.inner.harvest_tick()
    }
}

/// Hardware-blind [`EventSource`] demultiplexing an [`IrqChip`] and [`Timer`].
///
/// - When [`IrqChip::claim_pending`] yields `timer.irq_line()`, `TimerIrqEventSource`
///   services the comparator via [`Timer::harvest_tick`] (de-asserting level-sensitive PPI
///   lines *before* EOI), completes [`IrqChip::complete`], and emits [`KernelEvent::TimerTick`].
/// - All other interrupt lines pass straight through as [`KernelEvent::Interrupt`].
pub struct TimerIrqEventSource<I, T> {
    chip: I,
    timer: T,
}

impl<I, T> TimerIrqEventSource<I, T> {
    /// Code-free constructor pairing `chip` and `timer` into a unified [`EventSource`].
    pub const fn new(chip: I, timer: T) -> Self {
        Self { chip, timer }
    }
}

impl<I: IrqChip, T: Timer> EventSource for TimerIrqEventSource<I, T> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        let irq = self.chip.claim_pending()?;
        if irq != self.timer.irq_line() {
            return Some(KernelEvent::Interrupt(irq));
        }
        let delta = self.timer.harvest_tick();
        self.chip
            .complete(irq)
            .expect("TimerIrqEventSource failed to complete timer IRQ EOI");
        delta.map(|delta_ns| KernelEvent::TimerTick { delta_ns })
    }
}

/// Fixed-capacity `no_std` FIFO ring of scripted `delta_ns` values inside [`FakeTimer`].
struct TickScript<const N: usize> {
    deltas: [u64; N],
    head: usize,
    len: usize,
}

impl<const N: usize> TickScript<N> {
    const fn new() -> Self {
        Self {
            deltas: [0; N],
            head: 0,
            len: 0,
        }
    }

    fn push(&mut self, delta_ns: u64) {
        assert!(self.len < N, "FakeTimer scripted tick queue exhausted");
        let tail = (self.head + self.len) % N;
        self.deltas[tail] = delta_ns;
        self.len += 1;
    }

    fn pop(&mut self) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        let delta = self.deltas[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(delta)
    }
}

/// Cohesive arm/disarm transition counters inside [`FakeTimer`].
struct TransitionTally {
    arms: usize,
    disarms: usize,
}

impl TransitionTally {
    const fn new() -> Self {
        Self {
            arms: 0,
            disarms: 0,
        }
    }
}

/// First-class fake [`Timer`] (`FakeTimer`) for deterministic `no_std` unit testing.
pub struct FakeTimer<const MAX_TICKS: usize> {
    irq: IrqLine,
    state: ArmState,
    script: TickScript<MAX_TICKS>,
    tally: TransitionTally,
}

impl<const MAX_TICKS: usize> FakeTimer<MAX_TICKS> {
    /// Code-free constructor binding `irq` in [`ArmState::Disarmed`] with an empty tick queue.
    pub const fn new(irq: IrqLine) -> Self {
        Self {
            irq,
            state: ArmState::Disarmed,
            script: TickScript::new(),
            tally: TransitionTally::new(),
        }
    }

    /// Enqueues a scripted `delta_ns` tick reading to be returned by [`Timer::harvest_tick`].
    pub fn queue_tick(&mut self, delta_ns: u64) {
        self.script.push(delta_ns);
    }

    /// Returns the number of [`Timer::arm`] transitions executed on this fake timer.
    #[must_use]
    pub const fn arm_count(&self) -> usize {
        self.tally.arms
    }

    /// Returns the number of [`Timer::disarm`] transitions executed on this fake timer.
    #[must_use]
    pub const fn disarm_count(&self) -> usize {
        self.tally.disarms
    }
}

impl<const MAX_TICKS: usize> Timer for FakeTimer<MAX_TICKS> {
    fn irq_line(&self) -> IrqLine {
        self.irq
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        self.state = ArmState::Armed(quantum);
        self.tally.arms += 1;
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.state = ArmState::Disarmed;
        self.tally.disarms += 1;
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        match self.state {
            ArmState::Disarmed => None,
            ArmState::Armed(quantum) => Some(self.script.pop().unwrap_or(quantum.nanos().get())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::irq::{FakeIrqChip, SafeIrqChip};

    #[test]
    fn counter_clock_eliminates_cumulative_rounding_drift_on_fractional_frequencies() {
        // 54 MHz (Raspberry Pi 4 oscillator): 1 tick = 18.5185185... ns
        let freq = CounterFrequency::new(54_000_000).unwrap();
        let mut clock = CounterClock::new(freq, 1_000);

        let mut accumulated_deltas = 0_u64;
        // Simulate 54_000 ticks (exact 1_000_000 ns = 1 ms) in 1_000-tick steps:
        for step in 1..=54 {
            accumulated_deltas += clock.advance_to(1_000 + step * 1_000);
        }

        assert_eq!(accumulated_deltas, 1_000_000);
        assert_eq!(clock.settled_uptime().nanos(), 1_000_000);
    }

    #[test]
    fn counter_frequency_handles_multi_decade_ticks_without_u64_overflow() {
        let freq = CounterFrequency::new(62_500_000).unwrap();
        let ten_years_ticks = 62_500_000_u64 * 86_400 * 3_650;
        assert_eq!(
            freq.elapsed_nanos(ten_years_ticks),
            86_400_u64 * 3_650 * 1_000_000_000
        );

        // Sub-cycle quantum rounds up to at least 1 hardware tick:
        let one_ns = TimerQuantum::from_nanos(1).unwrap();
        assert_eq!(freq.ticks_for(one_ns).get(), 1);

        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        assert_eq!(freq.ticks_for(ten_ms).get(), 625_000);
    }

    #[test]
    fn safe_clamped_counted_and_traced_timer_decorators_compose() {
        let ppi = IrqLine::new(30);
        let min_q = TimerQuantum::from_micros(100).unwrap();
        let max_q = TimerQuantum::from_millis(1_000).unwrap();
        let cap_q = TimerQuantum::from_millis(50).unwrap();

        let mut raw = FakeTimer::<4>::new(ppi);
        raw.queue_tick(10_000_000);
        raw.queue_tick(250_000_000); // Simulated 250 ms VM pause -> clamped to 50 ms

        let mut ticks = 0_u64;
        let mut log = FakeConsole::<256>::new();

        {
            let mut safe_timer = SafeTimer::new(min_q, max_q, &mut raw);
            let mut clamped = ClampedDeltaTimer::new(cap_q, &mut safe_timer as &mut dyn Timer);
            let mut counted = CountedTimer::new(&mut ticks, &mut clamped as &mut dyn Timer);
            let mut timer = TracedTimer::new(&mut counted as &mut dyn Timer, &mut log);

            // Rejects sub-minimum 10 us quantum before touching hardware:
            let too_small = TimerQuantum::from_micros(10).unwrap();
            assert_eq!(timer.arm(too_small), Err(TimerFault::QuantumOutOfRange));
            assert_eq!(timer.harvest_tick(), None);

            // Valid 10 ms quantum arms and harvests clamped ticks (second same-quantum arm is elided):
            let ten_ms = TimerQuantum::from_millis(10).unwrap();
            timer.arm(ten_ms).unwrap();
            timer.arm(ten_ms).unwrap();
            assert_eq!(timer.harvest_tick(), Some(10_000_000));
            assert_eq!(timer.harvest_tick(), Some(50_000_000));

            // Idempotent disarm:
            timer.disarm().unwrap();
            timer.disarm().unwrap();
            assert_eq!(timer.harvest_tick(), None);
        }

        assert_eq!(ticks, 2);
        assert_eq!(raw.arm_count(), 1);
        assert_eq!(raw.disarm_count(), 1);
        let rendered = log.text().unwrap();
        assert!(rendered.contains("[TIMER] arm(10000ns) -> Err(QuantumOutOfRange)\n"));
        assert!(rendered.contains("[TIMER] arm(10000000ns) -> Ok(())\n"));
        assert!(rendered.contains("[TIMER] tick -> 10000000ns\n"));
        assert!(rendered.contains("[TIMER] tick -> 50000000ns\n"));
    }

    #[test]
    fn timer_irq_event_source_demuxes_timer_ppi_with_eoi_and_passes_peripheral_irqs() {
        let timer_ppi = IrqLine::new(30);
        let uart_spi = IrqLine::new(33);

        let mut raw_chip = FakeIrqChip::<64, 8>::new();
        raw_chip.unmask(timer_ppi).unwrap();
        raw_chip.unmask(uart_spi).unwrap();
        raw_chip.raise(timer_ppi);
        raw_chip.raise(uart_spi);

        let mut timer = FakeTimer::<4>::new(timer_ppi);
        timer.arm(TimerQuantum::from_millis(10).unwrap()).unwrap();
        timer.queue_tick(10_000_500);

        {
            let mut safe_chip = SafeIrqChip::<_, 4>::new(64, &mut raw_chip);
            {
                let mut source = TimerIrqEventSource::new(&mut safe_chip, &mut timer);

                // Timer PPI is converted to TimerTick AND automatically EOI-completed:
                assert_eq!(
                    source.poll_event(),
                    Some(KernelEvent::TimerTick {
                        delta_ns: 10_000_500
                    })
                );

                // Peripheral SPI passes through as Interrupt(33) awaiting kernel/driver EOI:
                assert_eq!(source.poll_event(), Some(KernelEvent::Interrupt(uart_spi)));
                assert_eq!(source.poll_event(), None);
            }

            assert_eq!(
                safe_chip.complete(timer_ppi),
                Err(crate::irq::IrqFault::NotInFlight)
            );
            safe_chip.complete(uart_spi).unwrap();
        }

        assert_eq!(raw_chip.completed_count(), 2);
    }

    #[test]
    fn comparator_schedule_skips_missed_deadlines_in_constant_time_without_phase_drift() {
        let step = NonZeroU64::new(1_000).unwrap();
        let (mut sched, first) = ComparatorSchedule::arm_from(5_000, step);
        assert_eq!(first, 6_000);

        // Normal jitter (now = 6_042) advances strictly onto grid 7_000:
        assert_eq!(sched.advance_past(6_042), Some(7_000));

        // Prolonged host stall (now = 10_999, 3 missed deadlines) jumps in O(1) to 11_000:
        assert_eq!(sched.advance_past(10_999), Some(11_000));
    }
}
