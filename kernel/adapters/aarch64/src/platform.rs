#![forbid(unsafe_code)]

use badger_core::{
    Console, EventSource, HardwareCapabilities, IrqChip, IrqEventSource, KernelEvent, KernelIntent,
    Mmu, Platform, PlatformFault, PrioritizedEventSource,
};

use crate::cpu::{Aarch64Cpu, El1IrqWindow};

/// Bare-metal ARMv8-A (`AArch64`) hardware [`Platform`] composed over an injected
/// synchronous trap [`EventSource`], a decorated [`IrqChip`], and a 4-level [`Mmu`].
pub struct Aarch64Platform<S, I, M> {
    cpu: Aarch64Cpu,
    traps: S,
    irq_chip: I,
    mmu: M,
}

impl<S, I, M> Aarch64Platform<S, I, M> {
    /// Code-free primary constructor binding `cpu`, synchronous `traps`, `irq_chip`, and `mmu`.
    pub const fn new(cpu: Aarch64Cpu, traps: S, irq_chip: I, mmu: M) -> Self {
        Self {
            cpu,
            traps,
            irq_chip,
            mmu,
        }
    }
}

impl<S: EventSource, I: IrqChip, M> Aarch64Platform<S, I, M> {
    fn poll_pending(&mut self) -> Option<KernelEvent> {
        PrioritizedEventSource::new(&mut self.traps, IrqEventSource::new(&mut self.irq_chip))
            .poll_event()
    }
}

impl<S: EventSource, I: IrqChip, M: Mmu> Platform for Aarch64Platform<S, I, M> {
    fn announce(&self, console: &mut dyn Console) {
        self.cpu.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.cpu.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        if let Some(event) = self.poll_pending() {
            return event;
        }

        El1IrqWindow::new().pulse();

        self.poll_pending().unwrap_or_else(|| {
            self.cpu.relax();
            KernelEvent::IdleWake
        })
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        intent.execute(&mut self.mmu, &mut self.irq_chip)
    }
}
