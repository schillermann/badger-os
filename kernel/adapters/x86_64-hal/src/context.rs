//! x86_64 Ring-3 (`CPL=3`) user execution context bank ([`X86ContextBank`]) implementing
//! `badger-core::ContextBank` + `EventSource`, with composable *Elegant Objects* decorators
//! ([`CanonicalContextBank`], [`CountedContextBank`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    ContextBank, ContextFault, DomainId, EventSource, KernelEvent, SyscallPayload, TaskBootstrap,
};

use crate::idt::{X86SyscallAbi, X86TrapFrame};
use crate::pte::X86Va;

/// Zero-heap x86_64 Ring-3 execution context bank holding up to `MAX_DOMAINS` user frames.
pub struct X86ContextBank<const MAX_DOMAINS: usize = 16> {
    frames: [Option<X86TrapFrame>; MAX_DOMAINS],
    active: DomainId,
}

impl<const MAX_DOMAINS: usize> X86ContextBank<MAX_DOMAINS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            frames: [None; MAX_DOMAINS],
            active: DomainId::KERNEL,
        }
    }

    /// Returns the currently selected [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active
    }

    /// Inspects the saved Ring-3 [`X86TrapFrame`] for `domain`, if spawned.
    #[must_use]
    pub fn frame(&self, domain: DomainId) -> Option<&X86TrapFrame> {
        self.frames.get(usize::from(domain.raw()))?.as_ref()
    }

    fn slot_index(&self, domain: DomainId) -> Result<usize, ContextFault> {
        if domain == DomainId::KERNEL {
            return Err(ContextFault::KernelDomainForbidden);
        }
        let idx = usize::from(domain.raw());
        if idx >= MAX_DOMAINS {
            return Err(ContextFault::InvalidDomain);
        }
        Ok(idx)
    }
}

impl<const MAX_DOMAINS: usize> Default for X86ContextBank<MAX_DOMAINS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_DOMAINS: usize> ContextBank for X86ContextBank<MAX_DOMAINS> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let idx = self.slot_index(bootstrap.domain())?;
        if self.frames[idx].is_some() {
            return Err(ContextFault::AlreadySpawned);
        }
        let mut frame = X86TrapFrame::user_initial(bootstrap.entry_pc(), bootstrap.stack_top());
        frame.rdi = bootstrap.arg0();
        self.frames[idx] = Some(frame);
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        if domain == DomainId::KERNEL {
            self.active = DomainId::KERNEL;
            return Ok(());
        }
        let idx = self.slot_index(domain)?;
        if self.frames[idx].is_none() {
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
        let idx = self.slot_index(domain)?;
        let frame = self.frames[idx].as_mut().ok_or(ContextFault::NotSpawned)?;
        X86SyscallAbi::from_payload(payload).write_into(frame);
        Ok(())
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        let idx = self.slot_index(domain)?;
        if self.frames[idx].is_none() {
            return Err(ContextFault::NotSpawned);
        }
        self.frames[idx] = None;
        if self.active == domain {
            self.active = DomainId::KERNEL;
        }
        Ok(())
    }
}

impl<const MAX_DOMAINS: usize> EventSource for X86ContextBank<MAX_DOMAINS> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        None
    }
}

/// [`ContextBank`] decorator verifying that `entry_pc` and `stack_top` are canonical
/// lower-half x86_64 user addresses before delegating to `origin`.
pub struct CanonicalContextBank<C> {
    origin: C,
}

impl<C> CanonicalContextBank<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`ContextBank`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
    }
}

impl<C: ContextBank> ContextBank for CanonicalContextBank<C> {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let pc_ok = X86Va::canonical(bootstrap.entry_pc()).is_some_and(X86Va::is_user);
        let sp_ok = X86Va::canonical(bootstrap.stack_top()).is_some_and(X86Va::is_user);
        if !pc_ok || !sp_ok {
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

/// [`ContextBank`] decorator counting spawns, selections, register imbues, and retirements.
pub struct CountedContextBank<C> {
    origin: C,
    spawns: u64,
    selects: u64,
    imbues: u64,
    retires: u64,
}

impl<C> CountedContextBank<C> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: C) -> Self {
        Self {
            origin,
            spawns: 0,
            selects: 0,
            imbues: 0,
            retires: 0,
        }
    }

    /// Total user tasks spawned.
    #[must_use]
    pub const fn spawns(&self) -> u64 {
        self.spawns
    }

    /// Total domain selections performed.
    #[must_use]
    pub const fn selects(&self) -> u64 {
        self.selects
    }

    /// Total register imbues performed.
    #[must_use]
    pub const fn imbues(&self) -> u64 {
        self.imbues
    }

    /// Total user tasks retired.
    #[must_use]
    pub const fn retires(&self) -> u64 {
        self.retires
    }

    /// Borrows the wrapped [`ContextBank`].
    #[must_use]
    pub const fn inner(&self) -> &C {
        &self.origin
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
        self.selects = self.selects.saturating_add(1);
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        self.origin.imbue_registers(domain, payload)?;
        self.imbues = self.imbues.saturating_add(1);
        Ok(())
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
    use crate::idt::{USER_CS_SELECTOR, USER_RFLAGS_DEFAULT, USER_SS_SELECTOR};

    #[test]
    fn canonical_and_counted_context_bank_validates_ring3_lifecycle() {
        let mut bank =
            CountedContextBank::new(CanonicalContextBank::new(X86ContextBank::<8>::new()));
        let dom = DomainId::new(1);

        // Reject higher-half kernel address for Ring-3 user entry.
        let bad = TaskBootstrap::new(dom, 0xFFFF_8000_0000_1000, 0x0000_7000_0000_0000, 0).unwrap();
        assert_eq!(bank.spawn(bad), Err(ContextFault::InvalidBootstrap));

        let good =
            TaskBootstrap::new(dom, 0x0000_0000_0040_0000, 0x0000_0000_0080_0000, 42).unwrap();
        bank.spawn(good).unwrap();
        bank.select(dom).unwrap();

        let frame = bank.inner().inner().frame(dom).unwrap();
        assert_eq!(frame.rip, 0x0040_0000);
        assert_eq!(frame.rsp, 0x0080_0000);
        assert_eq!(frame.rdi, 42);
        assert_eq!(frame.cs, USER_CS_SELECTOR as u64);
        assert_eq!(frame.ss, USER_SS_SELECTOR as u64);
        assert_eq!(frame.rflags, USER_RFLAGS_DEFAULT);

        bank.imbue_registers(
            dom,
            SyscallPayload::new([1, 2, 3, 4, 5, 6], badger_core::CapTransfer::None),
        )
        .unwrap();
        bank.retire(dom).unwrap();
        assert_eq!(bank.spawns(), 1);
        assert_eq!(bank.selects(), 1);
        assert_eq!(bank.imbues(), 1);
        assert_eq!(bank.retires(), 1);
    }
}
