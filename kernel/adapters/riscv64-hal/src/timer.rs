//! RISC-V Supervisor Timer (`rdtime` + SBI `set_timer` / `stimecmp`) implementing
//! [`badger_core::Timer`] with composable *Elegant Objects* decorators.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{IrqLine, Timer, TimerFault, TimerQuantum};

/// QEMU RISC-V 64 `virt` default timebase frequency (`10 MHz` = 100 ns per tick).
pub const VIRT_TIMEBASE_HZ: u64 = 10_000_000;
/// Synthetic [`IrqLine`] identifying Supervisor Timer Interrupt (`scause` async code 5).
pub const RISCV_SUPERVISOR_TIMER_IRQ: IrqLine = IrqLine::new(1005);
/// Nanoseconds per second.
const NANOS_PER_SEC: u128 = 1_000_000_000;

/// Hardware-blind RISC-V timebase & comparator contract (`<= 4` methods per *Elegant Objects* §3.1).
pub trait Timebase {
    /// Returns the monotonic `time` CSR tick counter.
    fn now_ticks(&self) -> u64;

    /// Programs the supervisor timer comparator (`SBI set_timer` or `stimecmp`) to fire at
    /// `deadline_ticks` and enables `sie.STIE`.
    fn program_deadline(&mut self, deadline_ticks: u64);

    /// Masks `sie.STIE` and schedules comparator to `u64::MAX` to silence timer interrupts.
    fn disarm_comparator(&mut self);

    /// Returns `true` if a supervisor timer interrupt is pending (`sip.STIP` or `now >= deadline`).
    fn is_pending(&self) -> bool;
}

impl<T: Timebase + ?Sized> Timebase for &mut T {
    fn now_ticks(&self) -> u64 {
        (**self).now_ticks()
    }

    fn program_deadline(&mut self, deadline_ticks: u64) {
        (**self).program_deadline(deadline_ticks);
    }

    fn disarm_comparator(&mut self) {
        (**self).disarm_comparator();
    }

    fn is_pending(&self) -> bool {
        (**self).is_pending()
    }
}

/// [`Timebase`] decorator enforcing monotonic non-decreasing deadlines so a stalled or wrapped
/// clock never arms a deadline in the past.
#[derive(Clone, Copy, Debug)]
pub struct MonotonicTimebase<B> {
    origin: B,
    last_deadline: u64,
}

impl<B> MonotonicTimebase<B> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self {
            origin,
            last_deadline: 0,
        }
    }

    /// Borrows the wrapped timebase.
    #[must_use]
    pub const fn inner(&self) -> &B {
        &self.origin
    }
}

impl<B: Timebase> Timebase for MonotonicTimebase<B> {
    fn now_ticks(&self) -> u64 {
        self.origin.now_ticks()
    }

    fn program_deadline(&mut self, deadline_ticks: u64) {
        let clamped = if deadline_ticks <= self.last_deadline {
            self.last_deadline.saturating_add(1)
        } else {
            deadline_ticks
        };
        self.last_deadline = clamped;
        self.origin.program_deadline(clamped);
    }

    fn disarm_comparator(&mut self) {
        self.origin.disarm_comparator();
    }

    fn is_pending(&self) -> bool {
        self.origin.is_pending()
    }
}

/// Deterministic fake [`Timebase`] for host unit testing.
#[derive(Clone, Copy, Debug)]
pub struct FakeTimebase {
    now: u64,
    deadline: u64,
    armed: bool,
}

impl FakeTimebase {
    /// Code-free primary constructor starting at tick `start_ticks`.
    #[must_use]
    pub const fn new(start_ticks: u64) -> Self {
        Self {
            now: start_ticks,
            deadline: u64::MAX,
            armed: false,
        }
    }

    /// Advances the simulated `time` counter by `ticks`.
    pub fn advance(&mut self, ticks: u64) {
        self.now = self.now.saturating_add(ticks);
    }

    /// Returns the currently programmed comparator deadline.
    #[must_use]
    pub const fn deadline(&self) -> u64 {
        self.deadline
    }

    /// Returns whether the comparator is armed.
    #[must_use]
    pub const fn is_armed(&self) -> bool {
        self.armed
    }
}

impl Timebase for FakeTimebase {
    fn now_ticks(&self) -> u64 {
        self.now
    }

    fn program_deadline(&mut self, deadline_ticks: u64) {
        self.deadline = deadline_ticks;
        self.armed = true;
    }

    fn disarm_comparator(&mut self) {
        self.deadline = u64::MAX;
        self.armed = false;
    }

    fn is_pending(&self) -> bool {
        self.armed && self.now >= self.deadline
    }
}

/// RISC-V Supervisor Timer implementing [`badger_core::Timer`] over any [`Timebase`].
#[derive(Clone, Copy, Debug)]
pub struct RiscvTimer<B> {
    timebase: B,
    freq_hz: u64,
    step_ticks: u64,
    last_harvest_ticks: u64,
    armed: bool,
}

impl<B: Timebase> RiscvTimer<B> {
    /// Code-free primary constructor binding `timebase` running at `freq_hz`.
    ///
    /// # Panics
    /// Panics if `freq_hz == 0`.
    #[must_use]
    pub const fn new(timebase: B, freq_hz: u64) -> Self {
        assert!(freq_hz > 0, "RISC-V timebase frequency must be non-zero");
        Self {
            timebase,
            freq_hz,
            step_ticks: 0,
            last_harvest_ticks: 0,
            armed: false,
        }
    }

    /// Secondary constructor configured for QEMU RISC-V `virt` (`10 MHz`).
    #[must_use]
    pub const fn virt(timebase: B) -> Self {
        Self::new(timebase, VIRT_TIMEBASE_HZ)
    }

    /// Borrows the underlying [`Timebase`].
    #[must_use]
    pub const fn timebase(&self) -> &B {
        &self.timebase
    }

    /// Mutably borrows the underlying [`Timebase`].
    pub fn timebase_mut(&mut self) -> &mut B {
        &mut self.timebase
    }

    fn quantum_to_ticks(&self, quantum: TimerQuantum) -> u64 {
        let nanos = u128::from(quantum.nanos().get());
        let ticks = (nanos * u128::from(self.freq_hz)) / NANOS_PER_SEC;
        let clamped = if ticks == 0 { 1 } else { ticks };
        u64::try_from(clamped).unwrap_or(u64::MAX)
    }

    fn ticks_to_nanos(&self, ticks: u64) -> u64 {
        let ns = (u128::from(ticks) * NANOS_PER_SEC) / u128::from(self.freq_hz);
        u64::try_from(ns).unwrap_or(u64::MAX)
    }
}

impl<B: Timebase> Timer for RiscvTimer<B> {
    fn irq_line(&self) -> IrqLine {
        RISCV_SUPERVISOR_TIMER_IRQ
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        let step = self.quantum_to_ticks(quantum);
        let now = self.timebase.now_ticks();
        self.step_ticks = step;
        self.last_harvest_ticks = now;
        self.armed = true;
        self.timebase.program_deadline(now.saturating_add(step));
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.armed = false;
        self.timebase.disarm_comparator();
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        if !self.armed || !self.timebase.is_pending() {
            return None;
        }
        let now = self.timebase.now_ticks();
        let elapsed_ticks = now.saturating_sub(self.last_harvest_ticks);
        self.last_harvest_ticks = now;
        self.timebase
            .program_deadline(now.saturating_add(self.step_ticks));
        Some(self.ticks_to_nanos(elapsed_ticks))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn riscv_timer_arms_at_10mhz_harvests_delta_ns_and_rearms_monotonically() {
        let tb = MonotonicTimebase::new(FakeTimebase::new(1_000));
        let mut timer = RiscvTimer::virt(tb);
        let quantum = TimerQuantum::from_millis(10).unwrap();

        timer.arm(quantum).unwrap();
        assert_eq!(timer.timebase().inner().deadline(), 101_000);
        assert_eq!(timer.harvest_tick(), None);

        // Advance exactly 10 ms (100_000 ticks at 10 MHz)
        let mut raw = FakeTimebase::new(1_000);
        let mut t2 = RiscvTimer::virt(&mut raw);
        t2.arm(quantum).unwrap();
        t2.timebase_mut().advance(100_000);
        assert_eq!(t2.harvest_tick(), Some(10_000_000));
        assert_eq!(t2.timebase().deadline(), 201_000);

        t2.disarm().unwrap();
        assert!(!t2.timebase().is_armed());
    }
}
