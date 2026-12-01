//! RISC-V 64 U-mode [`ContextBank`] and *Elegant Objects* decorators
//! ([`CanonicalContextBank`], [`CountedContextBank`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    ContextBank, ContextFault, DomainId, EventSource, KernelEvent, SyscallPayload, TaskBootstrap,
};

use crate::pte::SV39_USER_VA_LIMIT;
use crate::trap::{RiscvSyscallAbi, TrapFrame};

/// Fixed-capacity RISC-V 64 U-mode register context bank implementing [`badger_core::ContextBank`]
/// and [`badger_core::EventSource`].
pub struct RiscvContextBank<const MAX_TASKS: usize> {
    slots: [Option<(DomainId, TrapFrame)>; MAX_TASKS],
    active: DomainId,
    pending_event: Option<KernelEvent>,
}

impl<const MAX_TASKS: usize> RiscvContextBank<MAX_TASKS> {
    /// Code-free primary constructor initializing an empty U-mode context bank.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_TASKS],
            active: DomainId::KERNEL,
            pending_event: None,
        }
    }

    /// Returns the currently selected [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active
    }

    /// Borrows the saved [`TrapFrame`] for `domain`, if spawned.
    #[must_use]
    pub fn frame(&self, domain: DomainId) -> Option<&TrapFrame> {
        self.slots
            .iter()
            .flatten()
            .find(|(id, _)| *id == domain)
            .map(|(_, frame)| frame)
    }

    /// Mutably borrows the saved [`TrapFrame`] for `domain`, if spawned.
    pub fn frame_mut(&mut self, domain: DomainId) -> Option<&mut TrapFrame> {
        self.slots
            .iter_mut()
            .flatten()
            .find(|(id, _)| *id == domain)
            .map(|(_, frame)| frame)
    }

    /// Records a trap event harvested from the active U-mode `TrapFrame` so `poll_event()`
    /// delivers it into `badger-core`.
    pub fn record_trap_from_active(&mut self) -> Option<KernelEvent> {
        let domain = self.active;
        let frame = self.frame_mut(domain)?;
        let event = frame.to_kernel_event()?;
        if matches!(event, KernelEvent::Syscall(_)) {
            frame.advance_ecall_pc();
        }
        self.pending_event = Some(event);
        Some(event)
    }
}

impl<const MAX_TASKS: usize> Default for RiscvContextBank<MAX_TASKS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_TASKS: usize> ContextBank for RiscvContextBank<MAX_TASKS> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let domain = bootstrap.domain();
        if domain.raw() == DomainId::KERNEL.raw() {
            return Err(ContextFault::KernelDomainForbidden);
        }
        if self.frame(domain).is_some() {
            return Err(ContextFault::AlreadySpawned);
        }
        let free = self
            .slots
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(ContextFault::CapacityExhausted)?;
        *free = Some((
            domain,
            TrapFrame::for_user(
                bootstrap.entry_pc(),
                bootstrap.stack_top(),
                bootstrap.arg0(),
            ),
        ));
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if domain.raw() != DomainId::KERNEL.raw() && self.frame(domain).is_none() {
            return Err(ContextFault::NotSpawned);
        }
        self.active = domain;
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            return Err(ContextFault::KernelDomainForbidden);
        }
        let frame = self.frame_mut(domain).ok_or(ContextFault::NotSpawned)?;
        RiscvSyscallAbi::from_payload(payload).imbue_into(frame.regs_mut());
        Ok(())
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            return Err(ContextFault::KernelDomainForbidden);
        }
        for slot in &mut self.slots {
            if let Some((id, frame)) = slot {
                if *id == domain {
                    frame.scrub();
                    *slot = None;
                    if self.active == domain {
                        self.active = DomainId::KERNEL;
                    }
                    return Ok(());
                }
            }
        }
        Err(ContextFault::NotSpawned)
    }
}

impl<const MAX_TASKS: usize> EventSource for RiscvContextBank<MAX_TASKS> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.pending_event.take()
    }
}

/// [`ContextBank`] decorator enforcing canonical lower-half Sv39 U-mode `entry_pc` and `stack_top`
/// addresses (`< 256 GiB`) before spawning any user task.
#[derive(Clone, Debug)]
pub struct CanonicalContextBank<C> {
    origin: C,
}

impl<C> CanonicalContextBank<C> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped context bank.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }

    /// Mutably borrows the wrapped context bank.
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.origin
    }
}

impl<C: ContextBank> ContextBank for CanonicalContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        if bootstrap.entry_pc() >= SV39_USER_VA_LIMIT || bootstrap.stack_top() >= SV39_USER_VA_LIMIT
        {
            return Err(ContextFault::InvalidBootstrap);
        }
        self.origin.spawn(bootstrap)
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.select(domain)
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.retire(domain)
    }
}

impl<C: EventSource> EventSource for CanonicalContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

/// [`ContextBank`] telemetry decorator counting spawns, domain switches, register imbues, and
/// retirements.
#[derive(Clone, Debug)]
pub struct CountedContextBank<C> {
    origin: C,
    spawns: u64,
    switches: u64,
    retires: u64,
}

impl<C> CountedContextBank<C> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self {
            origin,
            spawns: 0,
            switches: 0,
            retires: 0,
        }
    }

    /// Total user tasks spawned.
    #[must_use]
    pub const fn spawns(&self) -> u64 {
        self.spawns
    }

    /// Total domain context selections.
    #[must_use]
    pub const fn switches(&self) -> u64 {
        self.switches
    }

    /// Total user tasks retired.
    #[must_use]
    pub const fn retires(&self) -> u64 {
        self.retires
    }

    /// Borrows the wrapped context bank.
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }

    /// Mutably borrows the wrapped context bank.
    pub fn inner_mut(&mut self) -> &mut C {
        &mut self.origin
    }
}

impl<C: ContextBank> ContextBank for CountedContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        self.origin.spawn(bootstrap)?;
        self.spawns = self.spawns.saturating_add(1);
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.select(domain)?;
        self.switches = self.switches.saturating_add(1);
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.origin.retire(domain)?;
        self.retires = self.retires.saturating_add(1);
        Ok(())
    }
}

impl<C: EventSource> EventSource for CountedContextBank<C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        self.origin.poll_event()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::{CapSlot, CapTransfer, IpcVerb};

    #[test]
    fn context_bank_spawns_imbues_selects_and_retires_with_decorators() {
        let mut bank =
            CountedContextBank::new(CanonicalContextBank::new(RiscvContextBank::<4>::new()));
        let domain = DomainId::new(1);
        let boot = TaskBootstrap::new(domain, 0x0040_0000, 0x0080_0000, 0x42).unwrap();

        bank.spawn(boot).unwrap();
        bank.select(domain).unwrap();

        let reply = SyscallPayload::ipc_request(
            IpcVerb::Reply,
            CapSlot::new(2),
            [1, 2, 3, 4, 5, 6],
            CapTransfer::None,
        );
        bank.imbue_registers(domain, reply).unwrap();
        let frame = bank.inner().inner().frame(domain).unwrap();
        assert_eq!(frame.reg(10), 1);
        assert_eq!(frame.reg(2), 0x0080_0000);

        bank.retire(domain).unwrap();
        assert_eq!(bank.spawns(), 1);
        assert_eq!(bank.switches(), 1);
        assert_eq!(bank.retires(), 1);
        assert!(bank.inner().inner().frame(domain).is_none());
    }

    #[test]
    fn canonical_context_bank_rejects_kernel_space_entry_pointer() {
        let mut bank = CanonicalContextBank::new(RiscvContextBank::<4>::new());
        let bad = TaskBootstrap::new(
            DomainId::new(1),
            SV39_USER_VA_LIMIT + 0x1000,
            0x0080_0000,
            0,
        )
        .unwrap();
        assert_eq!(bank.spawn(bad), Err(ContextFault::InvalidBootstrap));
    }
}
