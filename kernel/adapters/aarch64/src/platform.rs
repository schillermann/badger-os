#![forbid(unsafe_code)]

use badger_core::{
    Console, DomainId, EventSource, HardwareCapabilities, IrqChip, IrqEventSource, KernelEvent,
    KernelIntent, Platform, PlatformFault, PrioritizedEventSource,
};

use crate::cpu::{Aarch64Cpu, El1IrqWindow};

/// Bare-metal ARMv8-A (`AArch64`) hardware [`Platform`] composed over an injected
/// synchronous trap [`EventSource`] and a decorated [`IrqChip`].
pub struct Aarch64Platform<S, I> {
    cpu: Aarch64Cpu,
    traps: S,
    irq_chip: I,
}

impl<S, I> Aarch64Platform<S, I> {
    /// Code-free constructor binding `cpu`, synchronous `traps`, and `irq_chip`.
    pub const fn new(cpu: Aarch64Cpu, traps: S, irq_chip: I) -> Self {
        Self {
            cpu,
            traps,
            irq_chip,
        }
    }
}

impl<S: EventSource, I: IrqChip> Aarch64Platform<S, I> {
    fn poll_pending(&mut self) -> Option<KernelEvent> {
        PrioritizedEventSource::new(&mut self.traps, IrqEventSource::new(&mut self.irq_chip))
            .poll_event()
    }
}

impl<S: EventSource, I: IrqChip> Platform for Aarch64Platform<S, I> {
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
        match intent {
            KernelIntent::ActivateDomain(id) if id == DomainId::KERNEL => Ok(()),
            KernelIntent::FlushTlb => {
                self.cpu.flush_tlb_el1();
                Ok(())
            }
            KernelIntent::AcknowledgeIrq(irq) => self
                .irq_chip
                .complete(irq)
                .map_err(|_| PlatformFault::InvalidIrq),
            KernelIntent::ActivateDomain(_)
            | KernelIntent::MapPage { .. }
            | KernelIntent::UnmapPage { .. } => Err(PlatformFault::MmuNotReady),
        }
    }
}
