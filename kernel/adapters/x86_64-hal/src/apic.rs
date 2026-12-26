//! x86_64 Local APIC & I/O APIC interrupt controller ([`ApicIrqChip`]) and Local APIC
//! periodic timer ([`ApicTimer`]) implementing `badger-core::IrqChip` and `badger-core::Timer`,
//! with composable *Elegant Objects* decorators ([`SafeApicIrqChip`], [`CountedIrqChip`],
//! [`MonotonicTsc`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use core::cell::Cell;

use badger_core::{
    ComparatorSchedule, CounterClock, CounterFrequency, IrqChip, IrqFault, IrqLine, Timer,
    TimerFault, TimerQuantum,
};

use crate::io::{BusFault, MmioBus, PortBus};

/// Legacy 8259A Master PIC Interrupt Mask Register (IMR) I/O port (`0x21`).
pub const PIC1_DATA_PORT: u16 = 0x0021;
/// Legacy 8259A Slave PIC Interrupt Mask Register (IMR) I/O port (`0xA1`).
pub const PIC2_DATA_PORT: u16 = 0x00A1;
/// Mask byte disabling all 8 IRQ inputs on an 8259A PIC (`0xFF`).
pub const PIC_MASK_ALL: u8 = 0xFF;

/// One-shot legacy 8259A dual-PIC silencer masking all master (`0x21`) and slave (`0xA1`)
/// IRQ lines during Local/I/O APIC bring-up so legacy BIOS interrupts cannot interfere with
/// I/O APIC delivery.
pub struct LegacyPicSilencer<M, S> {
    master_data: M,
    slave_data: S,
}

impl<M, S> LegacyPicSilencer<M, S> {
    /// Primary code-free constructor binding confined master (`0x21`) and slave (`0xA1`) port buses.
    #[must_use]
    pub const fn new(master_data: M, slave_data: S) -> Self {
        Self {
            master_data,
            slave_data,
        }
    }

    /// Borrows the master PIC data port bus.
    #[must_use]
    pub const fn master(&self) -> &M {
        &self.master_data
    }

    /// Borrows the slave PIC data port bus.
    #[must_use]
    pub const fn slave(&self) -> &S {
        &self.slave_data
    }
}

impl<M: PortBus, S: PortBus> LegacyPicSilencer<M, S> {
    /// Masks all 16 legacy 8259A IRQ lines by writing `0xFF` to ports `0x21` and `0xA1`.
    pub fn mask_all(&mut self) -> Result<(), BusFault> {
        self.master_data.write_u8(PIC1_DATA_PORT, PIC_MASK_ALL)?;
        self.slave_data.write_u8(PIC2_DATA_PORT, PIC_MASK_ALL)
    }
}

/// Default Local APIC MMIO physical base (`0xFEE0_0000`).
pub const LAPIC_DEFAULT_PHYS: u64 = 0xFEE0_0000;
/// Default I/O APIC MMIO physical base (`0xFEC0_0000`).
pub const IOAPIC_DEFAULT_PHYS: u64 = 0xFEC0_0000;
/// Standard MMIO span of Local APIC / I/O APIC register pages (4 KiB).
pub const APIC_MMIO_SPAN: usize = 0x1000;

/// Local APIC End-Of-Interrupt register offset.
pub const LAPIC_REG_EOI: usize = 0x0B0;
/// Local APIC Spurious Interrupt Vector Register offset.
pub const LAPIC_REG_SVR: usize = 0x0F0;
/// Local APIC LVT Timer register offset.
pub const LAPIC_REG_LVT_TIMER: usize = 0x320;
/// Local APIC Timer Initial Count register offset.
pub const LAPIC_REG_TIMER_INIT: usize = 0x380;
/// Local APIC Timer Current Count register offset.
pub const LAPIC_REG_TIMER_CURR: usize = 0x390;
/// Local APIC Timer Divide Configuration register offset.
pub const LAPIC_REG_TIMER_DIV: usize = 0x3E0;

/// Local APIC SVR software enable bit (bit 8) + spurious vector `0xFF`.
pub const LAPIC_SVR_ENABLE: u32 = (1 << 8) | 0xFF;
/// LVT Timer masked bit (bit 16).
pub const LVT_MASKED: u32 = 1 << 16;
/// LVT Timer periodic mode bit (bit 17).
pub const LVT_PERIODIC: u32 = 1 << 17;
/// Divide by 16 configuration (`0b0011`).
pub const LAPIC_TIMER_DIV_16: u32 = 0x3;

/// I/O APIC indirect register selector offset (`IOREGSEL`).
pub const IOAPIC_REG_SEL: usize = 0x00;
/// I/O APIC indirect register window offset (`IOWIN`).
pub const IOAPIC_REG_WIN: usize = 0x10;
/// First I/O APIC redirection table entry index (`IOREDTBL0`).
pub const IOAPIC_REDTBL_BASE: u32 = 0x10;
/// Redirection entry mask bit (bit 16).
pub const IOAPIC_ENTRY_MASKED: u32 = 1 << 16;

/// First external IDT vector (vectors `0..32` are reserved for CPU exceptions).
pub const IRQ_VECTOR_BASE: u8 = 32;
/// Dedicated Local APIC timer IRQ line (mapped to IDT vector `32 + 24 = 56`).
pub const APIC_TIMER_IRQ_LINE: u32 = 24;
/// Standard I/O APIC GSI count (`0..24`) plus Local APIC timer line (`24`).
pub const APIC_MAX_LINES: u32 = 32;

/// Local APIC + I/O APIC interrupt controller implementing `badger-core::IrqChip`.
pub struct ApicIrqChip<L, I> {
    lapic: L,
    ioapic: I,
    unmasked: u32,
    pending: u32,
    in_flight: u32,
}

impl<L, I> ApicIrqChip<L, I> {
    /// Primary code-free constructor binding Local APIC (`lapic`) and I/O APIC (`ioapic`) MMIO buses.
    #[must_use]
    pub const fn new(lapic: L, ioapic: I) -> Self {
        Self {
            lapic,
            ioapic,
            unmasked: 0,
            pending: 0,
            in_flight: 0,
        }
    }

    /// Asserts a pending hardware interrupt on `irq` (invoked from IDT stub or host tests).
    pub fn raise(&mut self, irq: IrqLine) {
        if irq.raw() < APIC_MAX_LINES {
            self.pending |= 1u32 << irq.raw();
        }
    }

    /// Borrows the Local APIC MMIO bus.
    #[must_use]
    pub const fn lapic(&self) -> &L {
        &self.lapic
    }

    /// Borrows the I/O APIC MMIO bus.
    #[must_use]
    pub const fn ioapic(&self) -> &I {
        &self.ioapic
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RedirectionState {
    Masked,
    Unmasked,
}

impl<L: MmioBus, I: MmioBus> ApicIrqChip<L, I> {
    /// Enables the Local APIC via SVR (`0x1FF`) and masks all I/O APIC redirection entries.
    pub fn initialize(&mut self) {
        let _ = self.lapic.write_u32(LAPIC_REG_SVR, LAPIC_SVR_ENABLE);
        let mut gsi: u32 = 0;
        while gsi < APIC_TIMER_IRQ_LINE {
            self.write_ioapic_redir(
                gsi,
                u32::from(IRQ_VECTOR_BASE) + gsi,
                RedirectionState::Masked,
            );
            gsi += 1;
        }
    }

    fn write_ioapic_redir(&mut self, gsi: u32, vector: u32, state: RedirectionState) {
        let low_reg = IOAPIC_REDTBL_BASE + gsi * 2;
        let high_reg = low_reg + 1;
        let mask_bit = match state {
            RedirectionState::Masked => IOAPIC_ENTRY_MASKED,
            RedirectionState::Unmasked => 0,
        };
        let low_val = (vector & 0xFF) | mask_bit;
        let _ = self.ioapic.write_u32(IOAPIC_REG_SEL, low_reg);
        let _ = self.ioapic.write_u32(IOAPIC_REG_WIN, low_val);
        let _ = self.ioapic.write_u32(IOAPIC_REG_SEL, high_reg);
        let _ = self.ioapic.write_u32(IOAPIC_REG_WIN, 0);
    }
}

impl<L: MmioBus, I: MmioBus> IrqChip for ApicIrqChip<L, I> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let line = irq.raw();
        if line >= APIC_MAX_LINES {
            return Err(IrqFault::LineOutOfRange);
        }
        self.unmasked |= 1u32 << line;
        if line < APIC_TIMER_IRQ_LINE {
            self.write_ioapic_redir(
                line,
                u32::from(IRQ_VECTOR_BASE) + line,
                RedirectionState::Unmasked,
            );
        }
        Ok(())
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let line = irq.raw();
        if line >= APIC_MAX_LINES {
            return Err(IrqFault::LineOutOfRange);
        }
        self.unmasked &= !(1u32 << line);
        if line < APIC_TIMER_IRQ_LINE {
            self.write_ioapic_redir(
                line,
                u32::from(IRQ_VECTOR_BASE) + line,
                RedirectionState::Masked,
            );
        }
        Ok(())
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let deliverable = self.pending & self.unmasked & !self.in_flight;
        if deliverable == 0 {
            return None;
        }
        let line = deliverable.trailing_zeros();
        let bit = 1u32 << line;
        self.pending &= !bit;
        self.in_flight |= bit;
        Some(IrqLine::new(line))
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let line = irq.raw();
        if line >= APIC_MAX_LINES {
            return Err(IrqFault::LineOutOfRange);
        }
        let bit = 1u32 << line;
        if (self.in_flight & bit) == 0 {
            return Err(IrqFault::NotInFlight);
        }
        self.in_flight &= !bit;
        let _ = self.lapic.write_u32(LAPIC_REG_EOI, 0);
        Ok(())
    }
}

/// [`IrqChip`] decorator rejecting out-of-range GSI lines before delegating to `origin`.
pub struct SafeApicIrqChip<C> {
    origin: C,
    max_lines: u32,
}

impl<C> SafeApicIrqChip<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn with_limit(origin: C, max_lines: u32) -> Self {
        Self { origin, max_lines }
    }

    /// Secondary constructor bounding lines to [`APIC_MAX_LINES`].
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self::with_limit(origin, APIC_MAX_LINES)
    }

    /// Borrows the wrapped [`IrqChip`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }

    /// Mutably borrows the wrapped [`IrqChip`].
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.origin
    }
}

impl<C: IrqChip> IrqChip for SafeApicIrqChip<C> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if irq.raw() >= self.max_lines {
            return Err(IrqFault::LineOutOfRange);
        }
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if irq.raw() >= self.max_lines {
            return Err(IrqFault::LineOutOfRange);
        }
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.origin.claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if irq.raw() >= self.max_lines {
            return Err(IrqFault::LineOutOfRange);
        }
        self.origin.complete(irq)
    }
}

/// [`IrqChip`] decorator counting claimed and completed hardware interrupts.
pub struct CountedIrqChip<C> {
    origin: C,
    claimed: u64,
    completed: u64,
}

impl<C> CountedIrqChip<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self {
            origin,
            claimed: 0,
            completed: 0,
        }
    }

    /// Total interrupts claimed.
    #[must_use]
    pub const fn claimed(&self) -> u64 {
        self.claimed
    }

    /// Total interrupts completed with EOI.
    #[must_use]
    pub const fn completed(&self) -> u64 {
        self.completed
    }

    /// Borrows the wrapped [`IrqChip`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }

    /// Mutably borrows the wrapped [`IrqChip`].
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.origin
    }
}

impl<C: IrqChip> IrqChip for CountedIrqChip<C> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let claimed = self.origin.claim_pending()?;
        self.claimed = self.claimed.saturating_add(1);
        Some(claimed)
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.complete(irq)?;
        self.completed = self.completed.saturating_add(1);
        Ok(())
    }
}

/// Hardware-blind x86_64 Time-Stamp Counter (`RDTSC`) contract (`<= 2` methods).
pub trait TscSource {
    /// Reads the current monotonic tick counter.
    fn now_ticks(&self) -> u64;
}

impl<T: TscSource + ?Sized> TscSource for &T {
    fn now_ticks(&self) -> u64 {
        (**self).now_ticks()
    }
}

/// Deterministic fake [`TscSource`] for host tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeTsc {
    ticks: u64,
}

impl FakeTsc {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(ticks: u64) -> Self {
        Self { ticks }
    }

    /// Advances the fake TSC by `delta` cycles.
    pub fn advance(&mut self, delta: u64) {
        self.ticks = self.ticks.saturating_add(delta);
    }
}

impl TscSource for FakeTsc {
    fn now_ticks(&self) -> u64 {
        self.ticks
    }
}

/// [`TscSource`] decorator clamping readings so they never regress backwards across cores.
pub struct MonotonicTsc<T> {
    origin: T,
    floor: u64,
}

impl<T> MonotonicTsc<T> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: T, floor: u64) -> Self {
        Self { origin, floor }
    }
}

impl<T: TscSource> TscSource for MonotonicTsc<T> {
    fn now_ticks(&self) -> u64 {
        let reading = self.origin.now_ticks();
        if reading < self.floor {
            self.floor
        } else {
            reading
        }
    }
}

/// Local APIC periodic timer implementing `badger-core::Timer`.
pub struct ApicTimer<B, T> {
    lapic: B,
    tsc: T,
    clock: CounterClock,
    schedule: ComparatorSchedule,
    irq: IrqLine,
}

impl<B, T> ApicTimer<B, T> {
    /// Primary code-free constructor binding Local APIC MMIO bus, `tsc`, `frequency`, and `irq`.
    #[must_use]
    pub const fn with_irq(
        lapic: B,
        tsc: T,
        frequency: CounterFrequency,
        boot_ticks: u64,
        irq: IrqLine,
    ) -> Self {
        Self {
            lapic,
            tsc,
            clock: CounterClock::new(frequency, boot_ticks),
            schedule: ComparatorSchedule::Disarmed,
            irq,
        }
    }

    /// Secondary constructor targeting the standard [`APIC_TIMER_IRQ_LINE`].
    #[must_use]
    pub const fn new(lapic: B, tsc: T, frequency: CounterFrequency, boot_ticks: u64) -> Self {
        Self::with_irq(
            lapic,
            tsc,
            frequency,
            boot_ticks,
            IrqLine::new(APIC_TIMER_IRQ_LINE),
        )
    }

    /// Mutably borrows the underlying [`TscSource`] (for advancing fake clocks in tests).
    pub fn tsc_mut(&mut self) -> &mut T {
        &mut self.tsc
    }
}

impl<B: MmioBus, T: TscSource> Timer for ApicTimer<B, T> {
    fn irq_line(&self) -> IrqLine {
        self.irq
    }

    fn arm(&mut self, quantum: TimerQuantum) -> Result<(), TimerFault> {
        let step_ticks = self.clock.ticks_for(quantum);
        let now = self.tsc.now_ticks();
        let (schedule, _deadline) = ComparatorSchedule::arm_from(now, step_ticks);
        self.schedule = schedule;

        let vector = u32::from(IRQ_VECTOR_BASE) + self.irq.raw();
        let init_count = if step_ticks.get() > u64::from(u32::MAX) {
            u32::MAX
        } else {
            step_ticks.get() as u32
        };

        let _ = self
            .lapic
            .write_u32(LAPIC_REG_TIMER_DIV, LAPIC_TIMER_DIV_16);
        let _ = self
            .lapic
            .write_u32(LAPIC_REG_LVT_TIMER, LVT_PERIODIC | (vector & 0xFF));
        let _ = self.lapic.write_u32(LAPIC_REG_TIMER_INIT, init_count);
        Ok(())
    }

    fn disarm(&mut self) -> Result<(), TimerFault> {
        self.schedule = ComparatorSchedule::Disarmed;
        let _ = self.lapic.write_u32(LAPIC_REG_LVT_TIMER, LVT_MASKED);
        let _ = self.lapic.write_u32(LAPIC_REG_TIMER_INIT, 0);
        Ok(())
    }

    fn harvest_tick(&mut self) -> Option<u64> {
        let now = self.tsc.now_ticks();
        self.schedule.advance_past(now)?;
        Some(self.clock.advance_to(now))
    }
}

/// Default HPET MMIO physical base (`0xFED0_0000`).
pub const HPET_DEFAULT_PHYS: u64 = 0xFED0_0000;
/// Standard HPET MMIO register window size (1 KiB).
pub const HPET_MMIO_SPAN: usize = 0x0400;
/// HPET General Capabilities & ID register offset (`[63:32]` = clock period in femtoseconds).
pub const HPET_REG_GCAP_ID: usize = 0x000;
/// HPET General Configuration register offset (bit 0 = `ENABLE_CNF`).
pub const HPET_REG_GEN_CONF: usize = 0x010;
/// HPET Main Counter Value register offset.
pub const HPET_REG_MAIN_CNT: usize = 0x0F0;
/// HPET General Configuration `ENABLE_CNF` bit (starts the main counter).
pub const HPET_CONF_ENABLE: u64 = 1 << 0;
/// Femtoseconds per microsecond (`10^9`).
const FEMTOS_PER_MICROSECOND: u128 = 1_000_000_000;
/// Femtoseconds per second (`10^15`).
const FEMTOS_PER_SECOND: u128 = 1_000_000_000_000_000;
/// Maximum poll iterations while waiting for an HPET calibration window.
const MAX_CALIBRATION_SPINS: u32 = 20_000_000;

/// Hardware-blind HPET reference clock over an injected [`MmioBus`] (no legacy 8254 PIT needed).
pub struct HpetClock<B> {
    mmio: B,
    counter_64bit: bool,
}

impl<B> HpetClock<B> {
    /// Primary code-free constructor binding `mmio` and counter width (`64-bit` vs `32-bit`).
    #[must_use]
    pub const fn new(mmio: B, counter_64bit: bool) -> Self {
        Self {
            mmio,
            counter_64bit,
        }
    }

    /// Borrows the underlying HPET [`MmioBus`].
    #[must_use]
    pub const fn mmio(&self) -> &B {
        &self.mmio
    }
}

impl<B: MmioBus> HpetClock<B> {
    /// Enables the HPET main counter (`GEN_CONF.ENABLE_CNF = 1`).
    pub fn enable(&mut self) -> Result<(), BusFault> {
        let current = self.mmio.read_u64(HPET_REG_GEN_CONF)?;
        self.mmio
            .write_u64(HPET_REG_GEN_CONF, current | HPET_CONF_ENABLE)
    }

    /// Reads the advertised HPET clock tick period in femtoseconds (`GCAP_ID[63:32]`).
    pub fn period_fs(&self) -> Result<u32, BusFault> {
        let caps = self.mmio.read_u64(HPET_REG_GCAP_ID)?;
        let period = (caps >> 32) as u32;
        if period == 0 {
            Err(BusFault::OutOfRange)
        } else {
            Ok(period)
        }
    }

    /// Derives the HPET main counter frequency in Hz.
    pub fn frequency_hz(&self) -> Result<u64, BusFault> {
        let period = u128::from(self.period_fs()?);
        Ok((FEMTOS_PER_SECOND / period) as u64)
    }

    /// Computes how many HPET counter ticks correspond to `micros` microseconds.
    pub fn ticks_for_micros(&self, micros: u64) -> Result<u64, BusFault> {
        let period = u128::from(self.period_fs()?);
        let ticks = (u128::from(micros) * FEMTOS_PER_MICROSECOND) / period;
        Ok((ticks as u64).max(1))
    }

    /// Reads the current HPET main counter (32-bit or 64-bit per `counter_64bit`).
    pub fn counter(&self) -> Result<u64, BusFault> {
        if self.counter_64bit {
            self.mmio.read_u64(HPET_REG_MAIN_CNT)
        } else {
            Ok(u64::from(self.mmio.read_u32(HPET_REG_MAIN_CNT)?))
        }
    }

    /// Computes elapsed counter ticks from `start` to `now` honoring 32-bit or 64-bit wraparound.
    #[must_use]
    pub const fn elapsed(&self, start: u64, now: u64) -> u64 {
        if self.counter_64bit {
            now.wrapping_sub(start)
        } else {
            (now as u32).wrapping_sub(start as u32) as u64
        }
    }
}

/// Immutable result of calibrating the Local APIC periodic timer against a reference [`HpetClock`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CalibratedApicClock {
    apic_hz: u64,
    ticks_per_100hz: u32,
}

impl CalibratedApicClock {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(apic_hz: u64, ticks_per_100hz: u32) -> Self {
        Self {
            apic_hz,
            ticks_per_100hz,
        }
    }

    /// Calibrated Local APIC timer tick rate (after divide-by-16) in Hz.
    #[must_use]
    pub const fn apic_hz(self) -> u64 {
        self.apic_hz
    }

    /// Exact `LAPIC_REG_TIMER_INIT` reload count for a 100 Hz (10 ms) periodic tick.
    #[must_use]
    pub const fn ticks_per_100hz(self) -> u32 {
        self.ticks_per_100hz
    }

    /// Converts the calibrated rate into a `badger-core::CounterFrequency`.
    #[must_use]
    pub const fn counter_frequency(self) -> Option<CounterFrequency> {
        CounterFrequency::new(self.apic_hz)
    }
}

/// Calibrates the Local APIC timer against an ACPI [`HpetClock`] for accurate 100 Hz ticks
/// without any legacy 8254 PIT dependency.
pub struct ApicTimerCalibrator<L, H> {
    lapic: L,
    hpet: HpetClock<H>,
}

impl<L, H> ApicTimerCalibrator<L, H> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(lapic: L, hpet: HpetClock<H>) -> Self {
        Self { lapic, hpet }
    }
}

impl<L: MmioBus, H: MmioBus> ApicTimerCalibrator<L, H> {
    /// Measures the Local APIC timer countdown across `window_us` microseconds on HPET
    /// (e.g. `10_000` µs = 10 ms) and returns a [`CalibratedApicClock`].
    pub fn calibrate_micros(&mut self, window_us: u64) -> Result<CalibratedApicClock, BusFault> {
        if window_us == 0 {
            return Err(BusFault::OutOfRange);
        }
        self.hpet.enable()?;
        let target_hpet_ticks = self.hpet.ticks_for_micros(window_us)?;

        self.lapic
            .write_u32(LAPIC_REG_TIMER_DIV, LAPIC_TIMER_DIV_16)?;
        self.lapic.write_u32(LAPIC_REG_LVT_TIMER, LVT_MASKED)?;
        let start = self.hpet.counter()?;
        self.lapic.write_u32(LAPIC_REG_TIMER_INIT, u32::MAX)?;

        let mut spins = 0u32;
        while spins < MAX_CALIBRATION_SPINS {
            let now = self.hpet.counter()?;
            if self.hpet.elapsed(start, now) >= target_hpet_ticks {
                break;
            }
            spins += 1;
        }
        let remaining = self.lapic.read_u32(LAPIC_REG_TIMER_CURR)?;
        self.lapic.write_u32(LAPIC_REG_TIMER_INIT, 0)?;

        let elapsed_apic = u32::MAX.saturating_sub(remaining);
        if elapsed_apic == 0 || spins >= MAX_CALIBRATION_SPINS {
            return Err(BusFault::OutOfRange);
        }
        let apic_hz = ((u128::from(elapsed_apic) * 1_000_000u128) / u128::from(window_us)) as u64;
        let ticks_100hz = ((u128::from(apic_hz) / 100u128).clamp(1, u128::from(u32::MAX))) as u32;
        Ok(CalibratedApicClock::new(apic_hz.max(100), ticks_100hz))
    }
}

/// Femtoseconds per nanosecond (`10^6`).
const FEMTOS_PER_NANOSECOND: u128 = 1_000_000;

/// Narrow, dyn-compatible monotonic nanosecond clock contract (`R15`, `R16`, 1 method).
pub trait NanoClock {
    /// Returns monotonically non-decreasing elapsed nanoseconds.
    fn now_ns(&self) -> u64;
}

impl<C: NanoClock + ?Sized> NanoClock for &C {
    fn now_ns(&self) -> u64 {
        (**self).now_ns()
    }
}

/// Deterministic zero-heap fake [`NanoClock`] supporting both manual advances and automatic
/// per-read increments for host timeout and reset-delay tests (`R16`).
pub struct FakeNanoClock {
    now_ns: Cell<u64>,
    step_ns: u64,
}

impl FakeNanoClock {
    /// Primary code-free constructor with an optional per-read step increment.
    #[must_use]
    pub const fn stepping(start_ns: u64, step_ns: u64) -> Self {
        Self {
            now_ns: Cell::new(start_ns),
            step_ns,
        }
    }

    /// Secondary constructor creating a manually controlled fake clock starting at `start_ns`.
    #[must_use]
    pub const fn new(start_ns: u64) -> Self {
        Self::stepping(start_ns, 0)
    }

    /// Manually advances the clock by `delta_ns` nanoseconds.
    pub fn advance_ns(&self, delta_ns: u64) {
        self.now_ns.set(self.now_ns.get().saturating_add(delta_ns));
    }

    /// Inspects the current nanosecond reading without advancing by `step_ns`.
    #[must_use]
    pub fn peek_ns(&self) -> u64 {
        self.now_ns.get()
    }
}

impl NanoClock for FakeNanoClock {
    fn now_ns(&self) -> u64 {
        let cur = self.now_ns.get();
        if self.step_ns > 0 {
            self.now_ns.set(cur.saturating_add(self.step_ns));
        }
        cur
    }
}

/// Monotonic [`NanoClock`] backed by an ACPI [`HpetClock`], extending 32-bit or 64-bit hardware
/// counters across wraparound boundaries with zero heap and zero `unsafe`.
pub struct HpetNanoClock<B> {
    hpet: HpetClock<B>,
    period_fs: u32,
    last_raw: Cell<u64>,
    accumulated_ticks: Cell<u64>,
}

impl<B: MmioBus> HpetNanoClock<B> {
    /// Enables `hpet`, reads its architectural femtosecond period and baseline counter, and
    /// returns a monotonic nanosecond clock starting at `0 ns`.
    pub fn start(mut hpet: HpetClock<B>) -> Result<Self, BusFault> {
        hpet.enable()?;
        let period_fs = hpet.period_fs()?;
        let initial_raw = hpet.counter()?;
        Ok(Self {
            hpet,
            period_fs,
            last_raw: Cell::new(initial_raw),
            accumulated_ticks: Cell::new(0),
        })
    }

    /// Advertised HPET tick period in femtoseconds.
    #[must_use]
    pub const fn period_fs(&self) -> u32 {
        self.period_fs
    }
}

impl<B: MmioBus> NanoClock for HpetNanoClock<B> {
    fn now_ns(&self) -> u64 {
        let prev = self.last_raw.get();
        let cur = self.hpet.counter().unwrap_or(prev);
        let delta = self.hpet.elapsed(prev, cur);
        let total_ticks = self.accumulated_ticks.get().saturating_add(delta);
        self.last_raw.set(cur);
        self.accumulated_ticks.set(total_ticks);
        ((u128::from(total_ticks) * u128::from(self.period_fs)) / FEMTOS_PER_NANOSECOND) as u64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{BoundedMmio, BoundedPortBus, FakeMmioBus, FakePortBus};

    struct SteppingHpetBus {
        period_fs: u32,
        step_per_read: u64,
        counter: Cell<u64>,
        conf: u64,
    }

    impl SteppingHpetBus {
        const fn new(period_fs: u32, step_per_read: u64) -> Self {
            Self {
                period_fs,
                step_per_read,
                counter: Cell::new(0),
                conf: 0,
            }
        }
    }

    impl MmioBus for SteppingHpetBus {
        fn read_u32(&self, offset: usize) -> Result<u32, BusFault> {
            match offset {
                HPET_REG_MAIN_CNT => {
                    let cur = self.counter.get();
                    self.counter.set(cur.wrapping_add(self.step_per_read));
                    Ok(cur as u32)
                }
                _ => Ok(0),
            }
        }

        fn write_u32(&mut self, _offset: usize, _value: u32) -> Result<(), BusFault> {
            Ok(())
        }

        fn read_u64(&self, offset: usize) -> Result<u64, BusFault> {
            match offset {
                HPET_REG_GCAP_ID => Ok(u64::from(self.period_fs) << 32),
                HPET_REG_GEN_CONF => Ok(self.conf),
                HPET_REG_MAIN_CNT => {
                    let cur = self.counter.get();
                    self.counter.set(cur.wrapping_add(self.step_per_read));
                    Ok(cur)
                }
                _ => Ok(0),
            }
        }

        fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), BusFault> {
            if offset == HPET_REG_GEN_CONF {
                self.conf = value;
            }
            Ok(())
        }
    }

    #[test]
    fn hpet_calibrator_derives_exact_100hz_apic_timer_reload_without_pit() {
        // Intel NM10/ICH7 HPET period (~14.31818 MHz => 69_841_279 fs/tick).
        let hpet_bus = SteppingHpetBus::new(69_841_279, 50_000);
        let hpet = HpetClock::new(hpet_bus, false);
        assert_eq!(hpet.frequency_hz().unwrap(), 14_318_179);

        // Simulate 100_000 APIC ticks elapsed during a 10 ms calibration window -> 10 MHz APIC.
        let mut lapic = FakeMmioBus::<256>::new();
        lapic
            .write_u32(LAPIC_REG_TIMER_CURR, u32::MAX - 100_000)
            .unwrap();
        let mut calibrator = ApicTimerCalibrator::new(lapic, hpet);
        let calibrated = calibrator.calibrate_micros(10_000).unwrap();

        assert_eq!(calibrated.apic_hz(), 10_000_000);
        assert_eq!(calibrated.ticks_per_100hz(), 100_000);
        assert_eq!(
            calibrated.counter_frequency(),
            CounterFrequency::new(10_000_000)
        );
    }

    #[test]
    fn legacy_pic_silencer_masks_master_and_slave_imr_ports_to_0xff() {
        let mut master = FakePortBus::<4>::new();
        let mut slave = FakePortBus::<4>::new();
        {
            let master_bus = BoundedPortBus::new(&mut master, PIC1_DATA_PORT, 1);
            let slave_bus = BoundedPortBus::new(&mut slave, PIC2_DATA_PORT, 1);
            let mut silencer = LegacyPicSilencer::new(master_bus, slave_bus);
            silencer.mask_all().unwrap();
        }
        assert_eq!(master.read_u8(PIC1_DATA_PORT).unwrap(), PIC_MASK_ALL);
        assert_eq!(slave.read_u8(PIC2_DATA_PORT).unwrap(), PIC_MASK_ALL);
        assert_eq!(master.written_bytes(), &[PIC_MASK_ALL]);
        assert_eq!(slave.written_bytes(), &[PIC_MASK_ALL]);
    }

    #[test]
    fn legacy_pic_silencer_propagates_out_of_range_port_fault() {
        let master = BoundedPortBus::new(FakePortBus::<4>::new(), 0x3F8, 8);
        let slave = BoundedPortBus::new(FakePortBus::<4>::new(), PIC2_DATA_PORT, 1);
        let mut silencer = LegacyPicSilencer::new(master, slave);
        assert_eq!(silencer.mask_all(), Err(BusFault::OutOfRange));
    }

    #[test]
    fn decorated_apic_irq_chip_routes_ioapic_and_writes_lapic_eoi() {
        let lapic = BoundedMmio::new(FakeMmioBus::<256>::new(), APIC_MMIO_SPAN);
        let ioapic = BoundedMmio::new(FakeMmioBus::<64>::new(), 256);
        let mut apic = ApicIrqChip::new(lapic, ioapic);
        apic.initialize();

        let mut chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
        let irq = IrqLine::new(4);
        chip.unmask(irq).unwrap();
        chip.inner_mut().inner_mut().raise(irq);

        assert_eq!(chip.claim_pending(), Some(irq));
        chip.complete(irq).unwrap();
        assert_eq!(chip.claimed(), 1);
        assert_eq!(chip.completed(), 1);
        assert_eq!(chip.unmask(IrqLine::new(99)), Err(IrqFault::LineOutOfRange));
    }

    #[test]
    fn apic_timer_programs_lvt_and_harvests_monotonic_ticks() {
        let lapic = FakeMmioBus::<256>::new();
        let freq = CounterFrequency::new(1_000_000).unwrap();
        let mut timer = ApicTimer::new(lapic, FakeTsc::new(0), freq, 0);
        let quantum = TimerQuantum::from_millis(10).unwrap();

        timer.arm(quantum).unwrap();
        timer.tsc_mut().advance(10_000);
        let delta = timer.harvest_tick().unwrap();
        assert_eq!(delta, 10_000_000);
        timer.disarm().unwrap();
        assert!(timer.harvest_tick().is_none());
    }

    #[test]
    fn hpet_nano_clock_handles_32bit_counter_wraparound_monotonically() {
        // 100 ns per tick (10 MHz) starting right before 32-bit wraparound.
        let bus = SteppingHpetBus {
            period_fs: 100_000_000,
            step_per_read: 20,
            counter: Cell::new(u64::from(u32::MAX) - 9),
            conf: 0,
        };
        let clock = HpetNanoClock::start(HpetClock::new(bus, false)).unwrap();
        let dyn_clock: &dyn NanoClock = &clock;
        // Start consumed initial counter (`u32::MAX - 9`); next read returns `10` (delta = 20 ticks).
        assert_eq!(dyn_clock.now_ns(), 2_000);
        // Second read advances another 20 ticks -> 4_000 ns total.
        assert_eq!(dyn_clock.now_ns(), 4_000);
    }

    #[test]
    fn fake_nano_clock_supports_stepping_and_manual_advances() {
        let manual = FakeNanoClock::new(100);
        assert_eq!(manual.now_ns(), 100);
        manual.advance_ns(50);
        assert_eq!(manual.now_ns(), 150);

        let stepping = FakeNanoClock::stepping(0, 1_000_000);
        assert_eq!(stepping.now_ns(), 0);
        assert_eq!(stepping.now_ns(), 1_000_000);
        assert_eq!(stepping.now_ns(), 2_000_000);
    }
}
