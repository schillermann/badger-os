use badger_core::{
    Adapter, AdapterFault, Console, DomainId, HardwareCapabilities, KernelEvent, KernelIntent,
};

use crate::cpu::Aarch64Cpu;

/// Bare-metal ARMv8-A (`AArch64`) hardware [`Adapter`].
pub struct Aarch64Adapter {
    cpu: Aarch64Cpu,
}

impl Aarch64Adapter {
    /// Constructs an uninitialized bare-metal AArch64 adapter.
    pub const fn new(cpu: Aarch64Cpu) -> Self {
        Self { cpu }
    }
}

impl Adapter for Aarch64Adapter {
    fn announce(&self, console: &mut dyn Console) {
        self.cpu.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.cpu.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.cpu.relax();
        KernelEvent::IdleWake
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), AdapterFault> {
        match intent {
            KernelIntent::ActivateDomain(id) if id == DomainId::KERNEL => Ok(()),
            KernelIntent::FlushTlb => {
                self.cpu.flush_tlb_el1();
                Ok(())
            }
            KernelIntent::ActivateDomain(_)
            | KernelIntent::MapPage { .. }
            | KernelIntent::UnmapPage { .. } => Err(AdapterFault::MmuNotReady),
            KernelIntent::AcknowledgeIrq(_) => Err(AdapterFault::InvalidIrq),
        }
    }
}
