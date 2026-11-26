use badger_core::{
    ClampedDeltaTimer, ComparatorSchedule, Console, CounterClock, CounterFrequency, IrqLine,
    SafeTimer, Scribe, TaggedConsole, Timer, TimerFault, TimerQuantum,
};

use crate::cpu::Aarch64Cpu;
use crate::gic::LiveGicV2;
use crate::vectors::LiveTrapChannel;

/// ARMv8-A Non-secure `EL1` Physical Timer (`CNTP_*_EL0`) GIC PPI (`PPI 14` = `INTID 30`).
const CNTP_PPI_INTID: u32 = 30;

/// `CNTP_CTL_EL0` bit definitions:
const CNTP_CTL_ENABLE: u64 = 1 << 0;
const CNTP_CTL_IMASK: u64 = 1 << 1;
const CNTP_CTL_ISTATUS: u64 = 1 << 2;

/// `CNTKCTL_EL1` bits granting unprivileged `EL0` access to counters/timers (`EL0PTEN`, `EL0VTEN`,
/// `EVNTEN`, `EL0VCTEN`, `EL0PCTEN`). Must remain `0` so `TimerCap` mediates all clock access.
const CNTKCTL_EL0_ACCESS_MASK: u64 = (0b11 << 8) | (1 << 2) | 0b11;

/// Architectural floor (`50 µs`), ceiling (`1 s`), and single-tick spike clamp (`250 ms`).
const MIN_GENERIC_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const MAX_GENERIC_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(1_000) {
    Some(q) => q,
    None => unreachable!(),
};
const MAX_SINGLE_TICK_DELTA: TimerQuantum = match TimerQuantum::from_millis(250) {
    Some(q) => q,
    None => unreachable!(),
};

/// Domain classification of `CNTP_CTL_EL0` comparator state, replacing naked booleans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ComparatorStatus {
    /// Comparator is enabled, unmasked, and `ISTATUS == 1` (`CNTPCT_EL0 >= CNTP_CVAL_EL0`).
    Asserted,
    /// Comparator is disabled, masked, or awaiting its future `CNTP_CVAL_EL0` deadline.
    Quiet,
}

/// Cohesive value object encapsulating an ARMv8-A `CNTP_CTL_EL0` register word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CntpControl {
    bits: u64,
}

impl CntpControl {
    const ARMED: Self = Self {
        bits: CNTP_CTL_ENABLE,
    };
    const MASKED: Self = Self {
        bits: CNTP_CTL_IMASK,
    };

    const fn from_raw(bits: u64) -> Self {
        Self { bits }
    }

    const fn raw(self) -> u64 {
        self.bits
    }

    const fn status(self) -> ComparatorStatus {
        let active_mask = CNTP_CTL_ENABLE | CNTP_CTL_IMASK | CNTP_CTL_ISTATUS;
        if (self.bits & active_mask) == (CNTP_CTL_ENABLE | CNTP_CTL_ISTATUS) {
            ComparatorStatus::Asserted
        } else {
            ComparatorStatus::Quiet
        }
    }
}

/// Encapsulated `EL1` ARM Generic Timer system-register substrate.
#[derive(Clone, Copy)]
struct ArchTimerRegs {
    cpu: Aarch64Cpu,
}

impl ArchTimerRegs {
    const fn for_cpu(cpu: Aarch64Cpu) -> Self {
        Self { cpu }
    }

    const fn new() -> Self {
        Self::for_cpu(Aarch64Cpu::new())
    }

    fn lock_down_el0(self) {
        let _ = self.cpu;
        // SAFETY: Writing `0` to `CNTKCTL_EL1` at `EL1` traps all unprivileged `EL0` accesses to
        // `CNTPCT_EL0`, `CNTVCT_EL0`, `CNTP_*_EL0`, and `CNTV_*_EL0`, enforcing `TimerCap` isolation.
        unsafe {
            core::arch::asm!(
                "msr cntkctl_el1, xzr",
                "isb",
                options(nomem, nostack, preserves_flags),
            );
        }
    }

    fn verify_el0_locked(self) {
        let _ = self.cpu;
        let cntkctl: u64;
        // SAFETY: `CNTKCTL_EL1` is a standard `EL1` control register readable without side effects.
        unsafe {
            core::arch::asm!(
                "mrs {}, cntkctl_el1",
                out(reg) cntkctl,
                options(nomem, nostack, preserves_flags),
            );
        }
        assert_eq!(
            cntkctl & CNTKCTL_EL0_ACCESS_MASK,
            0,
            "CNTKCTL_EL1 leaked direct EL0 counter/timer access outside TimerCap"
        );
    }

    fn frequency(self) -> CounterFrequency {
        let _ = self.cpu;
        let raw_hz: u64;
        // SAFETY: `CNTFRQ_EL0` is readable at `EL1` (`CNTHCTL_EL2.EL1PCTEN = 1` configured in `_start`).
        unsafe {
            core::arch::asm!(
                "mrs {}, cntfrq_el0",
                out(reg) raw_hz,
                options(nomem, nostack, preserves_flags),
            );
        }
        CounterFrequency::new(raw_hz)
            .expect("CNTFRQ_EL0 reported invalid 0 Hz ARM Generic Timer frequency")
    }

    fn counter(self) -> u64 {
        let _ = self.cpu;
        let ticks: u64;
        // SAFETY: Preceding `isb` prevents speculative early reads of `CNTPCT_EL0` across prior
        // instructions; `CNTHCTL_EL2.EL1PCTEN = 1` permits `EL1` physical counter reads.
        unsafe {
            core::arch::asm!(
                "isb",
                "mrs {}, cntpct_el0",
                out(reg) ticks,
                options(nomem, nostack, preserves_flags),
            );
        }
        ticks
    }

    fn program_deadline(self, cval: u64) {
        let _ = self.cpu;
        let ctl = CntpControl::ARMED.raw();
        // SAFETY: Writing `CNTP_CVAL_EL0` followed by `CNTP_CTL_EL0 = ENABLE` (`IMASK = 0`) and `isb`
        // arms the `EL1` physical comparator (`CNTHCTL_EL2.EL1PCEN = 1` configured in `_start`).
        unsafe {
            core::arch::asm!(
                "msr cntp_cval_el0, {0}",
                "msr cntp_ctl_el0, {1}",
                "isb",
                in(reg) cval,
                in(reg) ctl,
                options(nomem, nostack, preserves_flags),
            );
        }
    }

    fn mask_comparator(self) {
        let _ = self.cpu;
        let ctl = CntpControl::MASKED.raw();
        // SAFETY: Writing `IMASK` (`ENABLE = 0`) to `CNTP_CTL_EL0` followed by `isb` immediately
        // de-asserts the level-sensitive PPI 30 output from the ARM Generic Timer.
        unsafe {
            core::arch::asm!(
                "msr cntp_ctl_el0, {}",
                "isb",
                in(reg) ctl,
                options(nomem, nostack, preserves_flags),
            );
        }
    }

    fn comparator_status(self) -> ComparatorStatus {
        let _ = self.cpu;
        let raw_ctl: u64;
        // SAFETY: `CNTP_CTL_EL0` is readable at `EL1` with zero memory or flag side effects.
        unsafe {
            core::arch::asm!(
                "mrs {}, cntp_ctl_el0",
                out(reg) raw_ctl,
                options(nomem, nostack, preserves_flags),
            );
        }
        CntpControl::from_raw(raw_ctl).status()
    }
}

/// Initialized, runtime-active ARMv8-A Generic Timer (`CNTP_*_EL0`) implementing [`Timer`].
///
/// Encapsulates strictly 3 cohesive domain objects (`ppi`, `clock`, `schedule`) and can only
/// be produced via [`TimerBlueprint::initialize`], eliminating temporal coupling.
pub struct LiveGenericTimer {
    ppi: IrqLine,
    clock: CounterClock,
    schedule: ComparatorSchedule,
}

impl LiveGenericTimer {
    /// Reports the calibrated oscillator frequency, PPI routing, and `EL0` isolation onto `console`.
    pub fn announce(&self, console: &mut dyn Console, configured_quantum: TimerQuantum) {
        Scribe::new(console).inscribe_line(format_args!(
            "ARM Generic Timer active (PPI {}, freq={}, quantum={}, EL0 gated)",
            self.ppi.raw(),
            self.clock.frequency(),
            configured_quantum,
        ));
    }

    /// Asserts in hardware that `CNTKCTL_EL1` traps direct `EL0` counter/timer reads (`TimerCap`).
    pub fn verify_el0_isolation(&self) {
        let _ = self.ppi;
        ArchTimerRegs::new().verify_el0_locked();
    }
}

impl Timer for LiveGenericTimer {
    fn irq_line(&self) -> IrqLine {
        self.ppi
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        let regs = ArchTimerRegs::new();
        let step = self.clock.ticks_for(quantum);
        let now = regs.counter();
        let (schedule, deadline) = ComparatorSchedule::arm_from(now, step);
        regs.program_deadline(deadline);
        self.schedule = schedule;
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        ArchTimerRegs::new().mask_comparator();
        self.schedule = ComparatorSchedule::Disarmed;
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        let regs = ArchTimerRegs::new();
        if regs.comparator_status() != ComparatorStatus::Asserted {
            return None;
        }
        let now = regs.counter();
        let next = self.schedule.advance_past(now)?;
        regs.program_deadline(next);
        Some(self.clock.advance_to(now))
    }
}

/// Envelope wrapping a [`Timer`] in [`ClampedDeltaTimer`] and [`SafeTimer`] using
/// AArch64 Generic Timer architectural quantum bounds (`50 µs .. 1 s`).
///
/// Keeps `MIN_GENERIC_QUANTUM`, `MAX_GENERIC_QUANTUM`, and `MAX_SINGLE_TICK_DELTA` private
/// inside `timer` (*No Public Constants*).
pub struct SafeGenericTimer<T> {
    inner: ClampedDeltaTimer<SafeTimer<T>>,
}

impl<T> SafeGenericTimer<T> {
    const fn from_inner(inner: ClampedDeltaTimer<SafeTimer<T>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `timer` with quantum bounds, elision, arming discipline,
    /// and single-tick spike clamping.
    pub const fn new(timer: T) -> Self {
        Self::from_inner(ClampedDeltaTimer::new(
            MAX_SINGLE_TICK_DELTA,
            SafeTimer::new(MIN_GENERIC_QUANTUM, MAX_GENERIC_QUANTUM, timer),
        ))
    }
}

impl<T: Timer> Timer for SafeGenericTimer<T> {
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

/// Bootstrap contract bringing up an uninitialized ARM Generic Timer into [`LiveGenericTimer`].
pub trait TimerBlueprint {
    /// Locks down `EL0` counter access, calibrates `CNTFRQ_EL0`, and returns [`LiveGenericTimer`].
    fn initialize(
        self,
        console: &mut dyn Console,
        gic: &mut LiveGicV2,
        traps: &LiveTrapChannel,
        quantum: TimerQuantum,
    ) -> LiveGenericTimer;
}

/// Uninitialized ARMv8-A Generic Timer blueprint (`CNTP_*_EL0` on `PPI 30`).
///
/// Does not implement [`Timer`], making uninitialized comparator operations unrepresentable.
#[derive(Clone, Copy)]
pub struct UnarmedGenericTimer {
    ppi: IrqLine,
}

impl UnarmedGenericTimer {
    /// Primary code-free constructor binding `ppi`.
    pub const fn with_ppi(ppi: IrqLine) -> Self {
        Self { ppi }
    }

    /// Secondary constructor targeting the architectural `CNTP` `PPI 30` line.
    pub const fn new() -> Self {
        Self::with_ppi(IrqLine::new(CNTP_PPI_INTID))
    }
}

impl Default for UnarmedGenericTimer {
    fn default() -> Self {
        Self::new()
    }
}

impl TimerBlueprint for UnarmedGenericTimer {
    fn initialize(
        self,
        console: &mut dyn Console,
        _gic: &mut LiveGicV2,
        _traps: &LiveTrapChannel,
        quantum: TimerQuantum,
    ) -> LiveGenericTimer {
        let regs = ArchTimerRegs::new();
        regs.lock_down_el0();
        regs.mask_comparator();

        let frequency = regs.frequency();
        let boot_ticks = regs.counter();

        let live = LiveGenericTimer {
            ppi: self.ppi,
            clock: CounterClock::new(frequency, boot_ticks),
            schedule: ComparatorSchedule::Disarmed,
        };
        {
            let mut timer_console = TaggedConsole::new(console, "[TIME ] ");
            live.announce(&mut timer_console, quantum);
        }
        live
    }
}
