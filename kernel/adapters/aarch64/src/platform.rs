#![forbid(unsafe_code)]

use badger_core::{
    Console, ContextBank, EventSource, FakeContextBank, HardwareCapabilities, HardwareSubstrate,
    IrqChip, KernelEvent, KernelIntent, Mmu, Platform, PlatformFault, PrioritizedEventSource,
    Timer,
};

use crate::cpu::{Aarch64Cpu, El1IrqWindow};

/// Bare-metal ARMv8-A (`AArch64`) hardware [`Platform`] composed over an injected
/// synchronous trap [`EventSource`] and a 4-plane [`HardwareSubstrate`]
/// (`Mmu` + `IrqChip` + `Timer` + `ContextBank`).
pub struct Aarch64Platform<S, M, I, T, C = FakeContextBank<16>> {
    cpu: Aarch64Cpu,
    traps: S,
    substrate: HardwareSubstrate<M, I, T, C>,
}

impl<S, M, I, T, C> Aarch64Platform<S, M, I, T, C> {
    /// Code-free primary constructor binding `cpu`, synchronous `traps`, and `substrate`.
    pub const fn new(cpu: Aarch64Cpu, traps: S, substrate: HardwareSubstrate<M, I, T, C>) -> Self {
        Self {
            cpu,
            traps,
            substrate,
        }
    }
}

impl<S: EventSource, M, I: IrqChip, T: Timer, C: EventSource> Aarch64Platform<S, M, I, T, C> {
    fn poll_pending(&mut self) -> Option<KernelEvent> {
        PrioritizedEventSource::new(&mut self.traps, &mut self.substrate).poll_event()
    }
}

impl<S: EventSource, M: Mmu, I: IrqChip, T: Timer, C: ContextBank + EventSource> Platform
    for Aarch64Platform<S, M, I, T, C>
{
    fn announce(&self, console: &mut dyn Console) {
        self.cpu.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.cpu.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        El1IrqWindow::new().pulse();
        if let Some(event) = self.poll_pending() {
            return event;
        }

        self.cpu.wait_for_interrupt();
        El1IrqWindow::new().pulse();

        self.poll_pending().unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        self.substrate.apply(intent)
    }
}
