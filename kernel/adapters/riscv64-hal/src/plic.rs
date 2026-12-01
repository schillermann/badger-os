//! RISC-V Platform-Level Interrupt Controller (PLIC) implementing [`badger_core::IrqChip`]
//! for QEMU RISC-V 64 `virt` (`0x0c00_0000`, S-mode context 1 on hart 0).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{BoundedIrqChip, IrqChip, IrqFault, IrqLine};

use crate::mmio::{BoundedMmio, MmioBus};

/// PLIC MMIO aperture size covering priority, enable, threshold, and claim/complete registers
/// for hart 0 S-mode (context 1).
pub const PLIC_SPAN_BYTES: usize = 0x20_2000;
/// QEMU `virt` PLIC S-mode context index for hart 0 (`2 * hart + 1 = 1`).
pub const PLIC_HART0_SMODE_CONTEXT: usize = 1;
/// Maximum supported external PLIC IRQ sources on QEMU `virt` (sources `1..=96`).
pub const PLIC_MAX_SOURCES: u32 = 96;

/// Register offset of interrupt source `irq` priority (`0x000000 + 4 * irq`).
const fn priority_offset(irq: u32) -> usize {
    (irq as usize) * 4
}

/// Register offset of S-mode enable bitmap word for `context` and `irq`.
const fn enable_offset(context: usize, irq: u32) -> usize {
    0x00_2000 + context * 0x80 + ((irq as usize) / 32) * 4
}

/// Register offset of S-mode priority threshold for `context`.
const fn threshold_offset(context: usize) -> usize {
    0x20_0000 + context * 0x1000
}

/// Register offset of S-mode claim/complete register for `context`.
const fn claim_offset(context: usize) -> usize {
    0x20_0004 + context * 0x1000
}

/// RISC-V PLIC interrupt controller implementing [`badger_core::IrqChip`] over any [`MmioBus`].
#[derive(Clone, Debug)]
pub struct PlicChip<B> {
    bus: BoundedMmio<B>,
    context: usize,
    max_sources: u32,
}

impl<B: MmioBus> PlicChip<B> {
    /// Code-free primary constructor binding `bus`, S-mode `context`, and `max_sources`.
    #[must_use]
    pub const fn new(bus: B, context: usize, max_sources: u32) -> Self {
        Self {
            bus: BoundedMmio::new(bus, PLIC_SPAN_BYTES),
            context,
            max_sources,
        }
    }

    /// Secondary constructor configured for QEMU `virt` hart 0 S-mode (`context = 1`).
    #[must_use]
    pub const fn virt_hart0(bus: B) -> Self {
        Self::new(bus, PLIC_HART0_SMODE_CONTEXT, PLIC_MAX_SOURCES)
    }

    /// Initializes the PLIC S-mode priority threshold to `0` so any enabled priority `>= 1` fires.
    pub fn initialize(&mut self) {
        let _ = self.bus.write_u32(threshold_offset(self.context), 0);
    }

    /// Borrows the underlying bounded MMIO bus.
    #[must_use]
    pub const fn bus(&self) -> &BoundedMmio<B> {
        &self.bus
    }

    const fn validate_source(&self, irq: IrqLine) -> Result<u32, IrqFault> {
        let raw = irq.raw();
        if raw == 0 || raw > self.max_sources {
            Err(IrqFault::LineOutOfRange)
        } else {
            Ok(raw)
        }
    }
}

impl<B: MmioBus> IrqChip for PlicChip<B> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let raw = self.validate_source(irq)?;
        self.bus
            .write_u32(priority_offset(raw), 1)
            .map_err(|_| IrqFault::LineOutOfRange)?;
        let reg = enable_offset(self.context, raw);
        let mask = 1_u32 << (raw % 32);
        let current = self
            .bus
            .read_u32(reg)
            .map_err(|_| IrqFault::LineOutOfRange)?;
        self.bus
            .write_u32(reg, current | mask)
            .map_err(|_| IrqFault::LineOutOfRange)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let raw = self.validate_source(irq)?;
        let reg = enable_offset(self.context, raw);
        let mask = 1_u32 << (raw % 32);
        let current = self
            .bus
            .read_u32(reg)
            .map_err(|_| IrqFault::LineOutOfRange)?;
        self.bus
            .write_u32(reg, current & !mask)
            .map_err(|_| IrqFault::LineOutOfRange)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let claimed = self.bus.read_u32(claim_offset(self.context)).ok()?;
        if claimed == 0 || claimed > self.max_sources {
            None
        } else {
            Some(IrqLine::new(claimed))
        }
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let raw = self.validate_source(irq)?;
        self.bus
            .write_u32(claim_offset(self.context), raw)
            .map_err(|_| IrqFault::LineOutOfRange)
    }
}

/// [`IrqChip`] telemetry decorator counting unmasks, masks, claims, and completions.
#[derive(Clone, Copy, Debug)]
pub struct CountedPlic<I> {
    origin: I,
    claims: u64,
    completions: u64,
}

impl<I> CountedPlic<I> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: I) -> Self {
        Self {
            origin,
            claims: 0,
            completions: 0,
        }
    }

    /// Total non-spurious interrupts claimed.
    #[must_use]
    pub const fn claims(&self) -> u64 {
        self.claims
    }

    /// Total interrupts completed (EOI written).
    #[must_use]
    pub const fn completions(&self) -> u64 {
        self.completions
    }

    /// Borrows the wrapped interrupt chip.
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.origin
    }
}

impl<I: IrqChip> IrqChip for CountedPlic<I> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        let claimed = self.origin.claim_pending()?;
        self.claims = self.claims.saturating_add(1);
        Some(claimed)
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.origin.complete(irq)?;
        self.completions = self.completions.saturating_add(1);
        Ok(())
    }
}

/// Composed safe PLIC envelope combining `badger-core`'s [`BoundedIrqChip`] with [`PlicChip`].
pub struct SafePlic<B> {
    inner: BoundedIrqChip<PlicChip<B>>,
}

impl<B: MmioBus> SafePlic<B> {
    /// Wraps `PlicChip::virt_hart0(bus)` inside `badger-core`'s [`BoundedIrqChip`].
    #[must_use]
    pub const fn virt_hart0(bus: B) -> Self {
        Self {
            inner: BoundedIrqChip::new(PLIC_MAX_SOURCES + 1, PlicChip::virt_hart0(bus)),
        }
    }
}

impl<B: MmioBus> IrqChip for SafePlic<B> {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.unmask(irq)
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.mask(irq)
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        self.inner.claim_pending()
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        self.inner.complete(irq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmio::MmioFault;

    /// Sparse register fake for testing PLIC's 2 MiB-apart enable & claim registers without
    /// allocating a 2 MiB array on the test stack.
    #[derive(Default)]
    struct SparsePlicBus {
        priority10: u32,
        enable0: u32,
        threshold: u32,
        claim_reg: u32,
        completed: u32,
    }

    impl MmioBus for SparsePlicBus {
        fn read_u8(&self, _offset: usize) -> Result<u8, MmioFault> {
            Err(MmioFault::UnalignedOffset)
        }

        fn write_u8(&mut self, _offset: usize, _value: u8) -> Result<(), MmioFault> {
            Err(MmioFault::UnalignedOffset)
        }

        fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
            Ok(match offset {
                0x28 => self.priority10,
                0x2080 => self.enable0,
                0x20_1000 => self.threshold,
                0x20_1004 => self.claim_reg,
                _ => 0,
            })
        }

        fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
            match offset {
                0x28 => self.priority10 = value,
                0x2080 => self.enable0 = value,
                0x20_1000 => self.threshold = value,
                0x20_1004 => self.completed = value,
                _ => {}
            }
            Ok(())
        }
    }

    #[test]
    fn plic_unmasks_claims_completes_and_rejects_reserved_irq_zero() {
        let bus = SparsePlicBus {
            claim_reg: 10,
            ..Default::default()
        };
        let mut chip = PlicChip::virt_hart0(bus);
        chip.initialize();
        assert_eq!(chip.unmask(IrqLine::new(0)), Err(IrqFault::LineOutOfRange));

        let mut counted = CountedPlic::new(chip);
        counted.unmask(IrqLine::new(10)).unwrap();
        assert_eq!(counted.inner().bus().inner().priority10, 1);
        assert_eq!(counted.inner().bus().inner().enable0, 1 << 10);

        assert_eq!(counted.claim_pending(), Some(IrqLine::new(10)));
        counted.complete(IrqLine::new(10)).unwrap();
        assert_eq!(counted.claims(), 1);
        assert_eq!(counted.completions(), 1);
        assert_eq!(counted.inner().bus().inner().completed, 10);

        counted.mask(IrqLine::new(10)).unwrap();
        assert_eq!(counted.inner().bus().inner().enable0, 0);
    }
}
