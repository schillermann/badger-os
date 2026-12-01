//! Audited RISC-V 64 S-mode CSR, SBI `ecall`, `sfence.vma`, and volatile MMIO bindings
//! bridging [`badger_riscv64`] contracts to RV64GC hardware.

use core::arch::asm;

use badger_core::{DomainId, VirtualPage};
use badger_riscv64::{MmioBus, MmioFault, RiscvCpuControl, SatpValue, Timebase, TlbFence};

/// `sie` / `sip` bit 5: Supervisor Timer Interrupt Enable / Pending.
const SIE_STIE: u64 = 1 << 5;
/// `sie` bit 9: Supervisor External Interrupt Enable (PLIC).
const SIE_SEIE: u64 = 1 << 9;
/// `sstatus` bit 1: Supervisor Interrupt Enable.
const SSTATUS_SIE: u64 = 1 << 1;

/// SBI v0.2 TIME extension ID (`"TIME"`).
const SBI_EXT_TIME: u64 = 0x5449_4d45;
/// SBI v0.2 SRST extension ID (`"SRST"`).
const SBI_EXT_SRST: u64 = 0x5352_5354;

/// Audited volatile MMIO register bus over a higher-half mapped RISC-V peripheral aperture.
#[derive(Clone, Copy)]
pub struct RawMmioBus {
    base: usize,
}

impl RawMmioBus {
    /// Code-free primary constructor binding `base` (higher-half virtual MMIO base address).
    #[must_use]
    pub const fn new(base: usize) -> Self {
        Self { base }
    }
}

impl MmioBus for RawMmioBus {
    fn read_u8(&self, offset: usize) -> Result<u8, MmioFault> {
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(MmioFault::OutOfBounds)?;
        // SAFETY: `self.base` is a kernel higher-half mapped MMIO aperture and `BoundedMmio`
        // enforces register span bounds before invoking `RawMmioBus`.
        Ok(unsafe { core::ptr::read_volatile(addr as *const u8) })
    }

    fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), MmioFault> {
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(MmioFault::OutOfBounds)?;
        // SAFETY: `self.base` is a kernel higher-half mapped MMIO aperture and `BoundedMmio`
        // enforces register span bounds before invoking `RawMmioBus`.
        unsafe { core::ptr::write_volatile(addr as *mut u8, value) };
        Ok(())
    }

    fn read_u32(&self, offset: usize) -> Result<u32, MmioFault> {
        if !offset.is_multiple_of(4) {
            return Err(MmioFault::UnalignedOffset);
        }
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(MmioFault::OutOfBounds)?;
        // SAFETY: `offset` is 4-byte aligned and `self.base` points to a mapped MMIO aperture.
        Ok(unsafe { core::ptr::read_volatile(addr as *const u32) })
    }

    fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), MmioFault> {
        if !offset.is_multiple_of(4) {
            return Err(MmioFault::UnalignedOffset);
        }
        let addr = self
            .base
            .checked_add(offset)
            .ok_or(MmioFault::OutOfBounds)?;
        // SAFETY: `offset` is 4-byte aligned and `self.base` points to a mapped MMIO aperture.
        unsafe { core::ptr::write_volatile(addr as *mut u32, value) };
        Ok(())
    }
}

/// Hardware RV64GC `satp` + `sfence.vma` TLB maintenance implementation.
#[derive(Clone, Copy, Default)]
pub struct HardwareTlbFence;

impl HardwareTlbFence {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl TlbFence for HardwareTlbFence {
    fn activate_satp(&mut self, satp: SatpValue) {
        let raw = satp.raw();
        // SAFETY: Writing `satp` with a validated higher-half-sharing Sv39 root table followed
        // by `sfence.vma` is the architectural S-mode address-space switch sequence.
        unsafe {
            asm!(
                "csrw satp, {0}",
                "sfence.vma zero, zero",
                in(reg) raw,
                options(nostack),
            );
        }
    }

    fn flush_page(&mut self, domain: DomainId, page: VirtualPage) {
        let va = page.raw();
        let asid = u64::from(domain.raw());
        // SAFETY: `sfence.vma va, asid` invalidates cached TLB entries for `(va, asid)`.
        unsafe {
            asm!(
                "sfence.vma {0}, {1}",
                in(reg) va,
                in(reg) asid,
                options(nostack),
            );
        }
    }

    fn flush_all(&mut self) {
        // SAFETY: `sfence.vma zero, zero` invalidates all non-global TLB entries.
        unsafe {
            asm!("sfence.vma zero, zero", options(nostack));
        }
    }
}

/// Hardware RV64GC `rdtime` + OpenSBI `TIME` extension (`set_timer`) implementation.
#[derive(Clone, Copy, Default)]
pub struct SbiTimebase;

impl SbiTimebase {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    fn sbi_set_timer(deadline: u64) {
        // SAFETY: OpenSBI v0.2 `TIME` extension (`EID=0x54494D45, FID=0`) programs the M-mode
        // `mtimecmp` comparator for the calling hart and clears `sip.STIP`.
        unsafe {
            asm!(
                "ecall",
                inout("a0") deadline => _,
                out("a1") _,
                in("a6") 0_u64,
                in("a7") SBI_EXT_TIME,
                options(nostack),
            );
        }
    }
}

impl Timebase for SbiTimebase {
    fn now_ticks(&self) -> u64 {
        let ticks: u64;
        // SAFETY: `rdtime` reads the architectural monotonic `time` CSR in S-mode.
        unsafe {
            asm!("rdtime {}", out(reg) ticks, options(nomem, nostack));
        }
        ticks
    }

    fn program_deadline(&mut self, deadline_ticks: u64) {
        Self::sbi_set_timer(deadline_ticks);
        // SAFETY: Enabling `sie.STIE` and `sie.SEIE` allows S-mode timer and PLIC interrupts.
        unsafe {
            asm!("csrs sie, {}", in(reg) (SIE_STIE | SIE_SEIE), options(nomem, nostack));
        }
    }

    fn disarm_comparator(&mut self) {
        // SAFETY: Masking `sie.STIE` stops supervisor timer interrupt delivery.
        unsafe {
            asm!("csrc sie, {}", in(reg) SIE_STIE, options(nomem, nostack));
        }
        Self::sbi_set_timer(u64::MAX);
    }

    fn is_pending(&self) -> bool {
        let sip: u64;
        // SAFETY: Reading `sip` inspects pending S-mode interrupt flags without side effects.
        unsafe {
            asm!("csrr {}, sip", out(reg) sip, options(nomem, nostack));
        }
        (sip & SIE_STIE) != 0
    }
}

/// Hardware RV64GC S-mode interrupt-window pulse and `wfi` idle wait.
#[derive(Clone, Copy, Default)]
pub struct SModeCpuControl;

impl SModeCpuControl {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Halts the current hart permanently via OpenSBI `SRST` shutdown or `wfi` loop.
    pub fn halt_forever(self) -> ! {
        // SAFETY: Mask S-mode interrupts and request clean OpenSBI `SRST` shutdown.
        unsafe {
            asm!("csrc sstatus, {}", in(reg) SSTATUS_SIE, options(nomem, nostack));
            asm!(
                "ecall",
                in("a0") 0_u64, // shutdown
                in("a1") 0_u64, // no reason
                in("a6") 0_u64,
                in("a7") SBI_EXT_SRST,
                options(nostack),
            );
        }
        loop {
            // SAFETY: `wfi` parks the hart in low-power idle if firmware did not power off.
            unsafe {
                asm!("wfi", options(nomem, nostack));
            }
        }
    }
}

impl RiscvCpuControl for SModeCpuControl {
    fn pulse_irq_window(&mut self) {
        // SAFETY: Briefly opens `sstatus.SIE` so pending timer/PLIC interrupts vector through
        // `stvec`, then closes `SIE` again before returning to `badger-core`.
        unsafe {
            asm!(
                "csrs sstatus, {0}",
                "nop",
                "csrc sstatus, {0}",
                in(reg) SSTATUS_SIE,
                options(nomem, nostack),
            );
        }
    }

    fn wait_for_interrupt(&mut self) {
        // SAFETY: `wfi` suspends execution until the next enabled interrupt arrives.
        unsafe {
            asm!("wfi", options(nomem, nostack));
        }
    }
}
