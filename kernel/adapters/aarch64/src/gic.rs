use badger_core::{Console, IrqChip, IrqFault, IrqLine, SafeIrqChip, Scribe, TaggedConsole};

use crate::mmio::MmioRegion;
use crate::vectors::LiveTrapChannel;

// GICv2 Distributor (`GICD`) register offsets:
const GICD_CTLR: usize = 0x0000;
const GICD_TYPER: usize = 0x0004;
const GICD_IGROUPR0: usize = 0x0080;
const GICD_ISENABLER0: usize = 0x0100;
const GICD_ICENABLER0: usize = 0x0180;
const GICD_ICPENDR0: usize = 0x0280;
const GICD_IPRIORITYR0: usize = 0x0400;
const GICD_ITARGETSR0: usize = 0x0800;
const GICD_SGIR: usize = 0x0f00;

// GICv2 CPU Interface (`GICC`) register offsets:
const GICC_CTLR: usize = 0x0000;
const GICC_PMR: usize = 0x0004;
const GICC_BPR: usize = 0x0008;
const GICC_IAR: usize = 0x000c;
const GICC_EOIR: usize = 0x0010;

const GIC_MAX_VALID_INTID: u32 = 1020;
const DEFAULT_IRQ_PRIORITY: u32 = 0xa0a0_a0a0;
const CPU0_TARGET_BYTES: u32 = 0x0101_0101;
const GICC_PRIORITY_UNMASK: u32 = 0xf0;
const SGIR_SELF_FILTER: u32 = 0b10 << 24;

/// Initialized, runtime-active ARM `GICv2` implementing [`IrqChip`].
///
/// Private fields guarantee `LiveGicV2` can only be obtained via [`GicBlueprint::initialize`],
/// making uninitialized GIC register operations unrepresentable at compile time.
pub struct LiveGicV2 {
    dist: MmioRegion,
    cpu_if: MmioRegion,
    lines: u32,
}

impl LiveGicV2 {
    /// Reports active GICv2 MMIO apertures and discovered line capacity onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "GICv2 active (dist={}, cpu={}, lines={})",
            self.dist, self.cpu_if, self.lines
        ));
    }

    /// Triggers Software Generated Interrupt `sgi_id` (`0..15`) directed to the calling CPU.
    pub fn send_sgi_self(&mut self, sgi_id: u8) {
        assert!(sgi_id < 16, "GICv2 SGI ID must be in 0..16");
        // SAFETY: `self.dist` maps the initialized `GICD` aperture and `GICD_SGIR` (`0x0f00`)
        // is a write-only 32-bit control register.
        unsafe {
            self.dist
                .write_u32(GICD_SGIR, SGIR_SELF_FILTER | u32::from(sgi_id));
            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
    }

    const fn validate_line(&self, irq: IrqLine) -> Result<(usize, u32), IrqFault> {
        let raw = irq.raw();
        if raw >= self.lines {
            return Err(IrqFault::LineOutOfRange);
        }
        let reg_index = (raw / 32) as usize * 4;
        let bit_mask = 1_u32 << (raw % 32);
        Ok((reg_index, bit_mask))
    }
}

impl IrqChip for LiveGicV2 {
    fn unmask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let (offset, mask) = self.validate_line(irq)?;
        // SAFETY: `validate_line` bounds `offset` within `GICD_ISENABLERn` of `self.dist`.
        unsafe {
            self.dist.write_u32(GICD_ISENABLER0 + offset, mask);
            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
        Ok(())
    }

    fn mask(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        let (offset, mask) = self.validate_line(irq)?;
        // SAFETY: `validate_line` bounds `offset` within `GICD_ICENABLERn` of `self.dist`.
        unsafe {
            self.dist.write_u32(GICD_ICENABLER0 + offset, mask);
            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
        Ok(())
    }

    fn claim_pending(&mut self) -> Option<IrqLine> {
        // SAFETY: `self.cpu_if` maps the initialized `GICC` aperture (`GICC_IAR` at `0x000c`).
        let iar = unsafe { self.cpu_if.read_u32(GICC_IAR) };
        let intid = iar & 0x3ff;
        if intid >= GIC_MAX_VALID_INTID {
            None
        } else {
            Some(IrqLine::new(intid))
        }
    }

    fn complete(&mut self, irq: IrqLine) -> Result<(), IrqFault> {
        if irq.raw() >= self.lines {
            return Err(IrqFault::LineOutOfRange);
        }
        // SAFETY: `self.cpu_if` maps `GICC` (`GICC_EOIR` at `0x0010`); primary core 0 has
        // `CPUID == 0` (`bits [12:10]`), so `irq.raw()` matches the `GICC_IAR` token.
        unsafe {
            self.cpu_if.write_u32(GICC_EOIR, irq.raw());
            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
        Ok(())
    }
}

/// Envelope wrapping an [`IrqChip`] in [`SafeIrqChip`] with GICv2's non-spurious INTID ceiling.
///
/// Keeps `GIC_MAX_VALID_INTID` (`1020`) encapsulated privately inside `gic` (*No Public Constants*).
pub struct SafeGicV2<I, const MAX_ACTIVE: usize> {
    inner: SafeIrqChip<I, MAX_ACTIVE>,
}

impl<I, const MAX_ACTIVE: usize> SafeGicV2<I, MAX_ACTIVE> {
    const fn from_inner(inner: SafeIrqChip<I, MAX_ACTIVE>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `gic` with GICv2 INTID bounds and EOI tracking.
    pub const fn new(gic: I) -> Self {
        Self::from_inner(SafeIrqChip::new(GIC_MAX_VALID_INTID, gic))
    }
}

impl<I: IrqChip, const MAX_ACTIVE: usize> IrqChip for SafeGicV2<I, MAX_ACTIVE> {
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

/// Bootstrap contract bringing up an uninitialized GICv2 into [`LiveGicV2`].
pub trait GicBlueprint {
    /// Programs hardware tables, announces status onto `console`, and returns [`LiveGicV2`].
    fn initialize(self, console: &mut dyn Console, traps: &LiveTrapChannel) -> LiveGicV2;
}

/// Uninitialized `GICv2` blueprint (`GICD` + `GICC` [`MmioRegion`]s).
///
/// Does not implement [`IrqChip`], preventing temporal-coupling bugs prior to bootstrap.
#[derive(Clone, Copy)]
pub struct UnarmedGicV2 {
    dist: MmioRegion,
    cpu_if: MmioRegion,
}

impl UnarmedGicV2 {
    /// Code-free constructor binding `dist` (`GICD`) and `cpu_if` (`GICC`) apertures.
    pub const fn new(dist: MmioRegion, cpu_if: MmioRegion) -> Self {
        Self { dist, cpu_if }
    }

    fn line_capacity(self) -> u32 {
        // SAFETY: `self.dist` maps the board's `GICD` aperture (`GICD_TYPER` at `0x0004`).
        let typer = unsafe { self.dist.read_u32(GICD_TYPER) };
        let raw_lines = ((typer & 0x1f) + 1) * 32;
        if raw_lines > GIC_MAX_VALID_INTID {
            GIC_MAX_VALID_INTID
        } else {
            raw_lines
        }
    }
}

impl GicBlueprint for UnarmedGicV2 {
    fn initialize(self, console: &mut dyn Console, _traps: &LiveTrapChannel) -> LiveGicV2 {
        let lines = self.line_capacity();
        // SAFETY: `self.dist` and `self.cpu_if` map valid QEMU `virt` GICv2 `GICD`/`GICC`
        // frames, and all register offsets are bounded by `lines <= 1020`.
        unsafe {
            self.dist.write_u32(GICD_CTLR, 0);

            let words = (lines / 32) as usize;
            for word in 1..words {
                self.dist.write_u32(GICD_ICENABLER0 + word * 4, u32::MAX);
                self.dist.write_u32(GICD_ICPENDR0 + word * 4, u32::MAX);
                self.dist.write_u32(GICD_IGROUPR0 + word * 4, 0);
            }

            let prio_words = (lines / 4) as usize;
            for word in 0..prio_words {
                self.dist
                    .write_u32(GICD_IPRIORITYR0 + word * 4, DEFAULT_IRQ_PRIORITY);
            }

            for word in 8..prio_words {
                self.dist
                    .write_u32(GICD_ITARGETSR0 + word * 4, CPU0_TARGET_BYTES);
            }

            self.dist.write_u32(GICD_ICENABLER0, 0xffff_0000);
            self.dist.write_u32(GICD_IGROUPR0, 0);
            self.dist.write_u32(GICD_ICPENDR0, u32::MAX);

            self.dist.write_u32(GICD_CTLR, 1);
            self.cpu_if.write_u32(GICC_PMR, GICC_PRIORITY_UNMASK);
            self.cpu_if.write_u32(GICC_BPR, 0);
            self.cpu_if.write_u32(GICC_CTLR, 1);

            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }

        let live = LiveGicV2 {
            dist: self.dist,
            cpu_if: self.cpu_if,
            lines,
        };
        {
            let mut gic_console = TaggedConsole::new(console, "[GIC  ] ");
            live.announce(&mut gic_console);
        }
        live
    }
}

/// Scoped GICv2 distributor gate permitting a single discovered SPI [`IrqLine`] to be unmasked
/// (re-armed) after its hardware interrupt source has been acknowledged.
#[cfg(feature = "profile-desktop")]
#[derive(Clone, Copy)]
pub struct GicSpiGate {
    dist: MmioRegion,
    irq: IrqLine,
}

#[cfg(feature = "profile-desktop")]
impl GicSpiGate {
    /// Code-free primary constructor binding the GICv2 `dist` aperture to one SPI `irq`.
    #[must_use]
    pub const fn new(dist: MmioRegion, irq: IrqLine) -> Self {
        Self { dist, irq }
    }

    /// Unmasks (arms) this SPI line in `GICD_ISENABLERn`.
    pub fn unmask(self) {
        let raw = self.irq.raw();
        assert!(raw < GIC_MAX_VALID_INTID, "GICv2 SPI line out of range");
        let offset = (raw / 32) as usize * 4;
        let mask = 1_u32 << (raw % 32);
        // SAFETY: `raw < GIC_MAX_VALID_INTID` bounds `offset` within `GICD_ISENABLERn` of the
        // `TTBR1_EL1`-mapped GICv2 distributor aperture, and `GICD_ISENABLERn` is write-1-to-set
        // (atomic bit-set without read-modify-write aliasing).
        unsafe {
            self.dist.write_u32(GICD_ISENABLER0 + offset, mask);
            core::arch::asm!("dsb sy", "isb", options(nostack, preserves_flags));
        }
    }
}
