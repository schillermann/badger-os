//! RISC-V 64 [`Platform`] adapter ([`Riscv64Platform`]) and [`AuditedPlatform`] decorator
//! connecting `badger-core` to RV64GC hardware or deterministic host fakes.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    AsidSupport, Console, ContextBank, EventSource, FakeContextBank, HardwareCapabilities,
    HardwareSubstrate, IommuSupport, IrqChip, KernelEvent, KernelIntent, Mmu, PacSupport, Platform,
    PlatformFault, PrioritizedEventSource, Scribe, Timer,
};

/// Hardware-blind RISC-V S-mode CPU idle/IRQ-window control contract (`<= 4` methods).
pub trait RiscvCpuControl {
    /// Briefly opens S-mode interrupts (`sstatus.SIE`) so pending timer/PLIC interrupts latch,
    /// then closes `SIE` again before returning to `badger-core`.
    fn pulse_irq_window(&mut self);

    /// Enters low-power wait-for-interrupt state (`wfi`).
    fn wait_for_interrupt(&mut self);
}

impl<C: RiscvCpuControl + ?Sized> RiscvCpuControl for &mut C {
    fn pulse_irq_window(&mut self) {
        (**self).pulse_irq_window();
    }

    fn wait_for_interrupt(&mut self) {
        (**self).wait_for_interrupt();
    }
}

/// Deterministic fake [`RiscvCpuControl`] counting `wfi` and IRQ window pulses for host tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeCpuControl {
    irq_pulses: u64,
    wfi_calls: u64,
}

impl FakeCpuControl {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            irq_pulses: 0,
            wfi_calls: 0,
        }
    }

    /// Number of S-mode IRQ window pulses executed.
    #[must_use]
    pub const fn irq_pulses(&self) -> u64 {
        self.irq_pulses
    }

    /// Number of `wfi` idle sleeps executed.
    #[must_use]
    pub const fn wfi_calls(&self) -> u64 {
        self.wfi_calls
    }
}

impl RiscvCpuControl for FakeCpuControl {
    fn pulse_irq_window(&mut self) {
        self.irq_pulses = self.irq_pulses.saturating_add(1);
    }

    fn wait_for_interrupt(&mut self) {
        self.wfi_calls = self.wfi_calls.saturating_add(1);
    }
}

/// RISC-V 64 (RV64GC / Sv39 / S-mode) CPU descriptor reporting silicon capabilities and
/// delegating `wfi` / `SIE` pulses to `C: RiscvCpuControl`.
#[derive(Clone, Copy, Debug)]
pub struct Riscv64Cpu<C = FakeCpuControl> {
    control: C,
    asid_bits: u8,
    iommu: IommuSupport,
}

impl<C> Riscv64Cpu<C> {
    /// Code-free primary constructor binding `control`, hardware `asid_bits`, and `iommu` support.
    #[must_use]
    pub const fn new(control: C, asid_bits: u8, iommu: IommuSupport) -> Self {
        Self {
            control,
            asid_bits,
            iommu,
        }
    }

    /// Secondary constructor for QEMU RISC-V 64 `virt` (16-bit Sv39 ASIDs, no IOMMU).
    #[must_use]
    pub const fn qemu_virt(control: C) -> Self {
        Self::new(control, 16, IommuSupport::Absent)
    }

    /// Reports RISC-V 64 execution state onto `console`.
    pub fn announce(&self, console: &mut dyn Console) {
        let mut scribe = Scribe::new(&mut *console);
        scribe.println("[riscv64] Architecture: RV64GC (Sv39 MMU, S-mode Kernel / U-mode User)");
        self.capabilities().announce(console);
    }

    /// Returns negotiated RISC-V 64 [`HardwareCapabilities`].
    #[must_use]
    pub const fn capabilities(&self) -> HardwareCapabilities {
        let asid = if self.asid_bits == 0 {
            AsidSupport::Absent
        } else {
            AsidSupport::Hardware {
                bits: self.asid_bits,
            }
        };
        HardwareCapabilities::new(asid, self.iommu, PacSupport::Absent)
    }

    /// Borrows the underlying CPU control adapter.
    #[must_use]
    pub const fn control(&self) -> &C {
        &self.control
    }
}

impl<C: RiscvCpuControl> Riscv64Cpu<C> {
    /// Pulses the S-mode interrupt window.
    pub fn pulse_irq_window(&mut self) {
        self.control.pulse_irq_window();
    }

    /// Executes `wfi` idle wait.
    pub fn wait_for_interrupt(&mut self) {
        self.control.wait_for_interrupt();
    }
}

/// RISC-V 64 hardware [`Platform`] composed over an injected synchronous trap [`EventSource`]
/// and `badger-core`'s 4-plane [`HardwareSubstrate`] (`Mmu` + `IrqChip` + `Timer` + `ContextBank`).
pub struct Riscv64Platform<S, M, I, T, C = FakeContextBank<16>, K = FakeCpuControl> {
    cpu: Riscv64Cpu<K>,
    traps: S,
    substrate: HardwareSubstrate<M, I, T, C>,
}

impl<S, M, I, T, C, K> Riscv64Platform<S, M, I, T, C, K> {
    /// Code-free primary constructor binding `cpu`, synchronous `traps`, and `substrate`.
    #[must_use]
    pub const fn new(
        cpu: Riscv64Cpu<K>,
        traps: S,
        substrate: HardwareSubstrate<M, I, T, C>,
    ) -> Self {
        Self {
            cpu,
            traps,
            substrate,
        }
    }

    /// Borrows the underlying [`Riscv64Cpu`].
    #[must_use]
    pub const fn cpu(&self) -> &Riscv64Cpu<K> {
        &self.cpu
    }

    /// Mutably borrows the synchronous trap [`EventSource`].
    pub fn traps_mut(&mut self) -> &mut S {
        &mut self.traps
    }
}

impl<S: EventSource, M, I: IrqChip, T: Timer, C: EventSource, K> Riscv64Platform<S, M, I, T, C, K> {
    fn poll_pending(&mut self) -> Option<KernelEvent> {
        PrioritizedEventSource::new(&mut self.traps, &mut self.substrate).poll_event()
    }
}

impl<
        S: EventSource,
        M: Mmu,
        I: IrqChip,
        T: Timer,
        C: ContextBank + EventSource,
        K: RiscvCpuControl,
    > Platform for Riscv64Platform<S, M, I, T, C, K>
{
    fn announce(&self, console: &mut dyn Console) {
        self.cpu.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.cpu.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.cpu.pulse_irq_window();
        if let Some(event) = self.poll_pending() {
            return event;
        }
        self.cpu.wait_for_interrupt();
        self.cpu.pulse_irq_window();
        self.poll_pending().unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        self.substrate.apply(intent)
    }
}

/// [`Platform`] telemetry decorator counting delivered events, applied intents, and rejected
/// faults without altering platform semantics.
#[derive(Clone, Debug)]
pub struct AuditedPlatform<P> {
    origin: P,
    events: u64,
    intents_ok: u64,
    intents_err: u64,
}

impl<P> AuditedPlatform<P> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: P) -> Self {
        Self {
            origin,
            events: 0,
            intents_ok: 0,
            intents_err: 0,
        }
    }

    /// Total events delivered by `next_event()`.
    #[must_use]
    pub const fn events(&self) -> u64 {
        self.events
    }

    /// Total intents applied successfully.
    #[must_use]
    pub const fn intents_ok(&self) -> u64 {
        self.intents_ok
    }

    /// Total intents rejected with a [`PlatformFault`].
    #[must_use]
    pub const fn intents_err(&self) -> u64 {
        self.intents_err
    }

    /// Borrows the wrapped platform.
    #[must_use]
    pub const fn inner(&self) -> &P {
        &self.origin
    }

    /// Mutably borrows the wrapped platform.
    pub fn inner_mut(&mut self) -> &mut P {
        &mut self.origin
    }
}

impl<P: Platform> Platform for AuditedPlatform<P> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        let ev = self.origin.next_event();
        self.events = self.events.saturating_add(1);
        ev
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match self.origin.apply(intent) {
            Ok(()) => {
                self.intents_ok = self.intents_ok.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.intents_err = self.intents_err.saturating_add(1);
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{CanonicalContextBank, RiscvContextBank};
    use crate::mmu::{FakeTlbFence, SafeSv39Mmu, Sv39Mmu};
    use crate::timer::{FakeTimebase, RiscvTimer};
    use crate::trap::RingTrapQueue;
    use badger_core::{
        CapSlot, CapTransfer, DomainId, DriverAdmissionPolicy, FakeConsole, FakeIrqChip,
        FrameAddress, IpcVerb, PageAccess, SyscallPayload, VirtualPage,
    };

    #[test]
    fn riscv64_platform_runs_with_unmodified_badger_core_substrate_and_audited_decorator() {
        let mmu = SafeSv39Mmu::new(
            Sv39Mmu::<FakeTlbFence, 8, 16>::new(FakeTlbFence::new(), 0x8040_0000),
            7,
        );
        let irq = FakeIrqChip::<8, 8>::new();
        let timer = RiscvTimer::virt(FakeTimebase::new(0));
        let ctx = CanonicalContextBank::new(RiscvContextBank::<4>::new());
        let substrate = HardwareSubstrate::with_contexts(mmu, irq, timer, ctx);

        let mut traps = RingTrapQueue::<4>::new();
        let syscall = SyscallPayload::ipc_request(
            IpcVerb::Send,
            CapSlot::new(1),
            [1, 2, 3, 4, 5, 6],
            CapTransfer::None,
        );
        assert!(traps.push(KernelEvent::Syscall(syscall)));

        let mut platform = AuditedPlatform::new(Riscv64Platform::new(
            Riscv64Cpu::qemu_virt(FakeCpuControl::new()),
            traps,
            substrate,
        ));

        // Verify QEMU virt reports RequireVerifiedSafeRust because no IOMMU is present
        assert_eq!(
            platform.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );

        let mut console = FakeConsole::<256>::new();
        platform.announce(&mut console);
        assert!(console.text().unwrap().contains("RV64GC"));

        // Synchronous trap delivered first; second poll hits WFI and yields IdleWake
        assert_eq!(platform.next_event(), KernelEvent::Syscall(syscall));
        assert_eq!(platform.next_event(), KernelEvent::IdleWake);
        assert_eq!(platform.events(), 2);

        // Apply a valid Sv39 mapping intent and an invalid null-page mapping intent
        assert_eq!(
            platform.apply(KernelIntent::MapPage {
                domain: DomainId::new(1),
                page: VirtualPage::from_aligned(0x0040_0000).unwrap(),
                frame: FrameAddress::from_aligned(0x8050_0000).unwrap(),
                access: PageAccess::ReadExecute,
            }),
            Ok(())
        );
        assert_eq!(
            platform.apply(KernelIntent::MapPage {
                domain: DomainId::new(1),
                page: VirtualPage::from_aligned(0).unwrap(),
                frame: FrameAddress::from_aligned(0x8050_0000).unwrap(),
                access: PageAccess::ReadOnly,
            }),
            Err(PlatformFault::NullPageForbidden)
        );
        assert_eq!(platform.intents_ok(), 1);
        assert_eq!(platform.intents_err(), 1);
    }
}
