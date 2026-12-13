use core::fmt;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{DomainId, FrameAddress, PageAccess, VirtualPage};
use crate::ownership::{FrameDisposition, MemoryFault, OwnershipTransition, PageSpace};
use crate::platform::PlatformFault;

/// Cohesive 4 KiB virtual-to-physical translation specification with compile-time `W^X` access.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageMapping {
    domain: DomainId,
    page: VirtualPage,
    frame: FrameAddress,
    access: PageAccess,
}

impl PageMapping {
    /// Code-free primary constructor binding `domain`, `page`, `frame`, and `access`.
    pub const fn new(
        domain: DomainId,
        page: VirtualPage,
        frame: FrameAddress,
        access: PageAccess,
    ) -> Self {
        Self {
            domain,
            page,
            frame,
            access,
        }
    }

    /// Returns the target protection [`DomainId`].
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.domain
    }

    /// Returns the 4 KiB-aligned [`VirtualPage`].
    #[must_use]
    pub const fn page(self) -> VirtualPage {
        self.page
    }

    /// Returns the 4 KiB-aligned physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }

    /// Returns the `W^X`-safe [`PageAccess`] permissions.
    #[must_use]
    pub const fn access(self) -> PageAccess {
        self.access
    }
}

impl fmt::Display for PageMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "dom={} vpage={:#x} -> frame={:#x} ({})",
            self.domain.raw(),
            self.page.raw(),
            self.frame.raw(),
            self.access
        )
    }
}

/// Hardware memory-management unit contract (`VMSAv8-64`, `Sv48`, [`FakeMmu`]).
///
/// Named as a concrete hardware noun (`Mmu` rather than `-er`) with strictly 4 methods
/// (`< 5` per *Elegant Objects* §3.1). Composes cleanly with [`BoundedDomainMmu`],
/// [`SplitRealmMmu`], [`AsidElidedMmu`], [`SealedKernelMmu`], [`AliasGuardedMmu`],
/// [`OwnedMmu`], and [`TracedMmu`] decorators as well as the [`SafeMmu`] envelope.
pub trait Mmu {
    /// Switches the active user protection domain (`TTBR0_EL1` / `satp` / `CR3`).
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault>;

    /// Installs or updates a 4 KiB `W^X` translation described by `mapping`.
    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault>;

    /// Removes the 4 KiB translation at `(domain, page)` and invalidates its TLB entry.
    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault>;

    /// Invalidates non-global TLB entries across the active processor.
    fn flush_tlb(&mut self) -> Result<(), PlatformFault>;
}

impl<M: Mmu + ?Sized> Mmu for &mut M {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        (**self).activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        (**self).map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        (**self).unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        (**self).flush_tlb()
    }
}

/// Decorator rejecting any [`DomainId`] with `domain.raw() >= limit` before touching `origin`.
pub struct BoundedDomainMmu<M> {
    limit: u16,
    origin: M,
}

impl<M> BoundedDomainMmu<M> {
    /// Code-free primary constructor enforcing `domain.raw() < limit` around `origin`.
    pub const fn new(limit: u16, origin: M) -> Self {
        Self { limit, origin }
    }

    const fn check_domain(&self, domain: DomainId) -> Result<(), PlatformFault> {
        if domain.raw() < self.limit {
            Ok(())
        } else {
            Err(PlatformFault::InvalidDomain)
        }
    }
}

impl<M: Mmu> Mmu for BoundedDomainMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.check_domain(domain)?;
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.check_domain(mapping.domain())?;
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.check_domain(domain)?;
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// Decorator enforcing lower-half user (`TTBR0`) vs higher-half kernel (`TTBR1`) VA partitioning.
///
/// - Rejects [`VirtualPage::NULL`] (`0x0`) with [`PlatformFault::NullPageForbidden`].
/// - Restricts [`DomainId::KERNEL`] strictly to `page.raw() >= kernel_floor`.
/// - Restricts isolated user/driver domains strictly to `page.raw() <= user_ceiling`.
pub struct SplitRealmMmu<M> {
    user_ceiling: u64,
    kernel_floor: u64,
    origin: M,
}

impl<M> SplitRealmMmu<M> {
    /// Code-free primary constructor binding `user_ceiling`, `kernel_floor`, and `origin`.
    pub const fn new(user_ceiling: u64, kernel_floor: u64, origin: M) -> Self {
        Self {
            user_ceiling,
            kernel_floor,
            origin,
        }
    }

    const fn check_address(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Result<(), PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        if domain.raw() == DomainId::KERNEL.raw() {
            if page.raw() >= self.kernel_floor {
                Ok(())
            } else {
                Err(PlatformFault::InvalidVirtualAddress)
            }
        } else if page.raw() <= self.user_ceiling {
            Ok(())
        } else {
            Err(PlatformFault::InvalidVirtualAddress)
        }
    }
}

impl<M: Mmu> Mmu for SplitRealmMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.check_address(mapping.domain(), mapping.page())?;
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.check_address(domain, page)?;
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// Decorator eliding redundant [`Mmu::activate`] calls when the target [`DomainId`] is already active.
pub struct AsidElidedMmu<M> {
    active: DomainId,
    origin: M,
}

impl<M> AsidElidedMmu<M> {
    /// Primary code-free constructor binding `active` and `origin`.
    pub const fn with_active(active: DomainId, origin: M) -> Self {
        Self { active, origin }
    }

    /// Secondary constructor starting in [`DomainId::KERNEL`].
    pub const fn new(origin: M) -> Self {
        Self::with_active(DomainId::KERNEL, origin)
    }
}

impl<M: Mmu> Mmu for AsidElidedMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        if domain == self.active {
            return Ok(());
        }
        self.origin.activate(domain)?;
        self.active = domain;
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// Security [`Mmu`] decorator freezing [`DomainId::KERNEL`] translations after bootstrap.
///
/// Replaces mutable `is_sealed: bool` state flags with structural Decorator composition:
/// [`DomainId::KERNEL`] may still be activated (`EPD0 = 1`), while any runtime attempt to
/// `map` or `unmap` inside [`DomainId::KERNEL`] fails fast with [`PlatformFault::KernelSealed`].
pub struct SealedKernelMmu<M> {
    origin: M,
}

impl<M> SealedKernelMmu<M> {
    /// Code-free primary constructor sealing [`DomainId::KERNEL`] mutations around `origin`.
    pub const fn new(origin: M) -> Self {
        Self { origin }
    }
}

impl<M: Mmu> Mmu for SealedKernelMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.domain() == DomainId::KERNEL {
            return Err(PlatformFault::KernelSealed);
        }
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        if domain == DomainId::KERNEL {
            return Err(PlatformFault::KernelSealed);
        }
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// Fixed-capacity `no_std` shadow store of active [`PageMapping`]s.
struct MappingStore<const N: usize> {
    entries: [PageMapping; N],
    len: usize,
}

impl<const N: usize> MappingStore<N> {
    const PLACEHOLDER: PageMapping = PageMapping::new(
        DomainId::KERNEL,
        VirtualPage::NULL,
        FrameAddress::from_frame_index(0),
        PageAccess::ReadOnly,
    );

    const fn from_parts(entries: [PageMapping; N], len: usize) -> Self {
        Self { entries, len }
    }

    const fn new() -> Self {
        Self::from_parts([Self::PLACEHOLDER; N], 0)
    }

    fn active(&self) -> &[PageMapping] {
        &self.entries[..self.len]
    }

    fn slot_of(&self, domain: DomainId, page: VirtualPage) -> Option<usize> {
        self.active()
            .iter()
            .position(|entry| entry.domain() == domain && entry.page() == page)
    }

    fn validate_coexistence(&self, mapping: PageMapping) -> Result<Option<usize>, PlatformFault> {
        if mapping.page().is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        let existing_slot = self.slot_of(mapping.domain(), mapping.page());
        if existing_slot.is_none() && self.len >= N {
            return Err(PlatformFault::PageTableExhausted);
        }
        let conflicts = self.active().iter().enumerate().any(|(idx, other)| {
            Some(idx) != existing_slot
                && other.frame() == mapping.frame()
                && !mapping.access().coexists_with(other.access())
        });
        if conflicts {
            return Err(PlatformFault::FrameAliasForbidden);
        }
        Ok(existing_slot)
    }

    fn put(&mut self, slot: Option<usize>, mapping: PageMapping) {
        match slot {
            Some(idx) => self.entries[idx] = mapping,
            None => {
                self.entries[self.len] = mapping;
                self.len += 1;
            }
        }
    }

    fn remove_slot(&mut self, slot: usize) {
        self.len -= 1;
        self.entries[slot] = self.entries[self.len];
    }
}

/// Invariant-enforcing [`Mmu`] decorator guarding `1 Writer XOR N Readers` frame aliasing,
/// `0x0` null-page rejection, unmap validity, and active-mapping capacity (`MAX_MAPPINGS`).
pub struct AliasGuardedMmu<M, const MAX_MAPPINGS: usize> {
    store: MappingStore<MAX_MAPPINGS>,
    origin: M,
}

impl<M, const MAX_MAPPINGS: usize> AliasGuardedMmu<M, MAX_MAPPINGS> {
    const fn from_parts(store: MappingStore<MAX_MAPPINGS>, origin: M) -> Self {
        Self { store, origin }
    }

    /// Secondary constructor wrapping `origin` with an empty `MAX_MAPPINGS` shadow table.
    pub const fn new(origin: M) -> Self {
        Self::from_parts(MappingStore::new(), origin)
    }

    /// Returns the count of distinct active `(domain, page)` translations currently installed.
    #[must_use]
    pub const fn active_mappings(&self) -> usize {
        self.store.len
    }
}

impl<M: Mmu, const MAX_MAPPINGS: usize> Mmu for AliasGuardedMmu<M, MAX_MAPPINGS> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        let slot = self.store.validate_coexistence(mapping)?;
        self.origin.map(mapping)?;
        self.store.put(slot, mapping);
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        let slot = self
            .store
            .slot_of(domain, page)
            .ok_or(PlatformFault::NotMapped)?;
        self.origin.unmap(domain, page)?;
        self.store.remove_slot(slot);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// Dual-role [`Mmu`] + [`PageSpace`] decorator authorizing every [`Mmu::map`] against [`PageSpace`].
///
/// Eliminates procedural `space.authorize_mapping(...)` boilerplate before `mmu.map(...)` and
/// exposes [`PageSpace`] directly so callers never need getters to manage frame ownership.
pub struct OwnedMmu<M, S> {
    space: S,
    origin: M,
}

impl<M, S> OwnedMmu<M, S> {
    /// Code-free primary constructor binding `space` and `origin`.
    pub const fn new(space: S, origin: M) -> Self {
        Self { space, origin }
    }
}

impl<M: Mmu, S: PageSpace> Mmu for OwnedMmu<M, S> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.page().is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        self.space
            .authorize_mapping(mapping.frame(), mapping.domain(), mapping.access())
            .map_err(|fault| match fault {
                MemoryFault::UntrackedFrame => PlatformFault::UnownedFrame,
                _ => PlatformFault::FrameAliasForbidden,
            })?;
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

impl<M, S: PageSpace> PageSpace for OwnedMmu<M, S> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.space.allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        self.space.transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        self.space.release_frame(frame, caller)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        self.space.authorize_mapping(frame, domain, access)
    }
}

/// Diagnostic [`Mmu`] decorator logging every operation onto an injected [`Console`].
pub struct TracedMmu<M, C> {
    origin: M,
    console: C,
}

impl<M, C> TracedMmu<M, C> {
    /// Code-free primary constructor binding `origin` and `console`.
    pub const fn new(origin: M, console: C) -> Self {
        Self { origin, console }
    }
}

impl<M: Mmu, C: Console> Mmu for TracedMmu<M, C> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        let outcome = self.origin.activate(domain);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MMU  ] ")).inscribe_line(format_args!(
            "activate(dom={}) -> {outcome:?}",
            domain.raw()
        ));
        outcome
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        let outcome = self.origin.map(mapping);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MMU  ] "))
            .inscribe_line(format_args!("map({mapping}) -> {outcome:?}"));
        outcome
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        let outcome = self.origin.unmap(domain, page);
        Scribe::new(TaggedConsole::new(&mut self.console, "[MMU  ] ")).inscribe_line(format_args!(
            "unmap(dom={}, vpage={:#x}) -> {outcome:?}",
            domain.raw(),
            page.raw()
        ));
        outcome
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        let outcome = self.origin.flush_tlb();
        Scribe::new(TaggedConsole::new(&mut self.console, "[MMU  ] "))
            .inscribe_line(format_args!("flush_tlb -> {outcome:?}"));
        outcome
    }
}

/// Envelope composing [`SplitRealmMmu`], [`BoundedDomainMmu`], and [`AsidElidedMmu`].
pub struct SafeMmu<M> {
    inner: SplitRealmMmu<BoundedDomainMmu<AsidElidedMmu<M>>>,
}

impl<M> SafeMmu<M> {
    const fn from_inner(inner: SplitRealmMmu<BoundedDomainMmu<AsidElidedMmu<M>>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor guarding `raw` with domain bounds, VA realm split, and ASID elision.
    pub const fn new(domain_limit: u16, user_ceiling: u64, kernel_floor: u64, raw: M) -> Self {
        Self::from_inner(SplitRealmMmu::new(
            user_ceiling,
            kernel_floor,
            BoundedDomainMmu::new(domain_limit, AsidElidedMmu::new(raw)),
        ))
    }
}

impl<M: Mmu> Mmu for SafeMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.inner.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.inner.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.inner.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.inner.flush_tlb()
    }
}

/// Encapsulated operation counters inside [`FakeMmu`].
#[derive(Clone, Copy)]
struct MmuCounters {
    activations: usize,
    flushes: usize,
}

impl MmuCounters {
    const fn from_parts(activations: usize, flushes: usize) -> Self {
        Self {
            activations,
            flushes,
        }
    }

    const fn new() -> Self {
        Self::from_parts(0, 0)
    }
}

/// First-class `no_std` fake [`Mmu`] (`FakeMmu`) for deterministic unit testing.
pub struct FakeMmu<const MAX_MAPPINGS: usize> {
    active_domain: DomainId,
    store: MappingStore<MAX_MAPPINGS>,
    counters: MmuCounters,
}

impl<const MAX_MAPPINGS: usize> FakeMmu<MAX_MAPPINGS> {
    const fn from_parts(
        active_domain: DomainId,
        store: MappingStore<MAX_MAPPINGS>,
        counters: MmuCounters,
    ) -> Self {
        Self {
            active_domain,
            store,
            counters,
        }
    }

    /// Secondary constructor starting in [`DomainId::KERNEL`] with zero mappings.
    pub const fn new() -> Self {
        Self::from_parts(DomainId::KERNEL, MappingStore::new(), MmuCounters::new())
    }

    /// Returns the currently active [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active_domain
    }

    /// Returns `(FrameAddress, PageAccess)` mapped at `(domain, page)`, if any.
    #[must_use]
    pub fn mapping_at(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.store
            .active()
            .iter()
            .find(|entry| entry.domain() == domain && entry.page() == page)
            .map(|entry| (entry.frame(), entry.access()))
    }

    /// Returns the number of domain-activation calls observed.
    #[must_use]
    pub const fn activation_count(&self) -> usize {
        self.counters.activations
    }

    /// Returns the number of `flush_tlb` calls observed.
    #[must_use]
    pub const fn flush_count(&self) -> usize {
        self.counters.flushes
    }
}

impl<const MAX_MAPPINGS: usize> Default for FakeMmu<MAX_MAPPINGS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_MAPPINGS: usize> Mmu for FakeMmu<MAX_MAPPINGS> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.active_domain = domain;
        self.counters.activations = self.counters.activations.saturating_add(1);
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        match self.store.slot_of(mapping.domain(), mapping.page()) {
            Some(slot) => {
                self.store.put(Some(slot), mapping);
                Ok(())
            }
            None if self.store.len < MAX_MAPPINGS => {
                self.store.put(None, mapping);
                Ok(())
            }
            None => Err(PlatformFault::PageTableExhausted),
        }
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        let slot = self
            .store
            .slot_of(domain, page)
            .ok_or(PlatformFault::NotMapped)?;
        self.store.remove_slot(slot);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.counters.flushes = self.counters.flushes.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::frame::FrameSpan;
    use crate::ownership::BoundedPageSpace;

    const USER_CEILING: u64 = 0x0000_ffff_ffff_f000;
    const KERNEL_FLOOR: u64 = 0xffff_0000_0000_0000;

    #[test]
    fn safe_mmu_enforces_domain_bounds_null_guard_and_canonical_realm_split() {
        let mut fake = FakeMmu::<8>::new();
        let frame = FrameAddress::from_frame_index(128);
        let user_page = VirtualPage::from_aligned(0x0000_0000_0040_0000).unwrap();
        let kernel_page = VirtualPage::from_aligned(0xffff_0000_4008_0000).unwrap();
        let non_canonical = VirtualPage::from_aligned(0x0001_0000_0000_0000).unwrap();

        {
            let mut mmu = SafeMmu::new(4, USER_CEILING, KERNEL_FLOOR, &mut fake);

            assert_eq!(
                mmu.map(PageMapping::new(
                    DomainId::new(1),
                    VirtualPage::NULL,
                    frame,
                    PageAccess::ReadWrite
                )),
                Err(PlatformFault::NullPageForbidden)
            );
            assert_eq!(
                mmu.activate(DomainId::new(4)),
                Err(PlatformFault::InvalidDomain)
            );
            assert_eq!(
                mmu.map(PageMapping::new(
                    DomainId::new(1),
                    kernel_page,
                    frame,
                    PageAccess::ReadOnly
                )),
                Err(PlatformFault::InvalidVirtualAddress)
            );
            assert_eq!(
                mmu.map(PageMapping::new(
                    DomainId::KERNEL,
                    user_page,
                    frame,
                    PageAccess::ReadOnly
                )),
                Err(PlatformFault::InvalidVirtualAddress)
            );
            assert_eq!(
                mmu.map(PageMapping::new(
                    DomainId::new(1),
                    non_canonical,
                    frame,
                    PageAccess::ReadOnly
                )),
                Err(PlatformFault::InvalidVirtualAddress)
            );

            mmu.map(PageMapping::new(
                DomainId::new(1),
                user_page,
                frame,
                PageAccess::ReadWrite,
            ))
            .unwrap();
            mmu.map(PageMapping::new(
                DomainId::KERNEL,
                kernel_page,
                frame,
                PageAccess::ReadExecute,
            ))
            .unwrap();

            mmu.activate(DomainId::KERNEL).unwrap();
            mmu.activate(DomainId::new(1)).unwrap();
            mmu.activate(DomainId::new(1)).unwrap();
        }

        assert_eq!(fake.activation_count(), 1);
        assert_eq!(fake.active_domain(), DomainId::new(1));
        assert_eq!(
            fake.mapping_at(DomainId::new(1), user_page),
            Some((frame, PageAccess::ReadWrite))
        );
        assert_eq!(
            fake.mapping_at(DomainId::KERNEL, kernel_page),
            Some((frame, PageAccess::ReadExecute))
        );
    }

    #[test]
    fn owned_alias_guarded_and_sealed_kernel_decorators_compose() {
        let mut fake = FakeMmu::<8>::new();
        let ram = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 8);
        let space = BoundedPageSpace::<1, 8>::new(ram, 4);
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let user_page = VirtualPage::from_page_number(16);
        let kernel_page = VirtualPage::from_aligned(0xffff_0000_4008_0000).unwrap();

        let mut guarded =
            AliasGuardedMmu::<_, 8>::new(SafeMmu::new(4, USER_CEILING, KERNEL_FLOOR, &mut fake));
        {
            let mut stack = OwnedMmu::new(space, SealedKernelMmu::new(&mut guarded));

            let frame = stack.allocate_exclusive(dom1).unwrap();

            // Kernel domain is sealed against post-boot map/unmap, though activating KERNEL works:
            assert_eq!(
                stack.unmap(DomainId::KERNEL, kernel_page),
                Err(PlatformFault::KernelSealed)
            );
            stack.activate(DomainId::KERNEL).unwrap();

            // Exclusive owner maps ReadWrite; foreign domain alias is blocked:
            stack
                .map(PageMapping::new(
                    dom1,
                    user_page,
                    frame,
                    PageAccess::ReadWrite,
                ))
                .unwrap();
            assert_eq!(
                stack.map(PageMapping::new(
                    dom2,
                    user_page,
                    frame,
                    PageAccess::ReadOnly,
                )),
                Err(PlatformFault::FrameAliasForbidden)
            );

            // Freeze in-place remap keeps active mapping count at 1 and permits Frozen sharing:
            stack
                .transition(frame, OwnershipTransition::Freeze { owner: dom1 })
                .unwrap();
            stack
                .transition(frame, OwnershipTransition::ShareFrozen)
                .unwrap();
            stack
                .map(PageMapping::new(
                    dom1,
                    user_page,
                    frame,
                    PageAccess::ReadOnly,
                ))
                .unwrap();
            assert_eq!(
                stack.map(PageMapping::new(
                    dom2,
                    user_page,
                    frame,
                    PageAccess::ReadWrite,
                )),
                Err(PlatformFault::FrameAliasForbidden)
            );
            stack
                .map(PageMapping::new(
                    dom2,
                    user_page,
                    frame,
                    PageAccess::ReadOnly,
                ))
                .unwrap();

            stack.unmap(dom1, user_page).unwrap();
            stack.unmap(dom2, user_page).unwrap();
            assert!(matches!(
                stack.release_frame(frame, dom2),
                Ok(FrameDisposition::Retained { .. })
            ));
            assert_eq!(
                stack.release_frame(frame, dom1),
                Ok(FrameDisposition::ReclaimedFrozen)
            );
        }
        assert_eq!(guarded.active_mappings(), 0);
    }

    #[test]
    fn traced_mmu_decorator_logs_operations_and_preserves_remap_and_unmap() {
        let mut log = FakeConsole::<512>::new();
        let mut fake = FakeMmu::<4>::new();
        let dom = DomainId::new(2);
        let page = VirtualPage::from_page_number(8);
        let frame = FrameAddress::from_frame_index(32);

        {
            let mut traced = TracedMmu::new(&mut fake, &mut log);
            traced.activate(dom).unwrap();
            traced
                .map(PageMapping::new(dom, page, frame, PageAccess::ReadWrite))
                .unwrap();
            traced
                .map(PageMapping::new(dom, page, frame, PageAccess::ReadOnly))
                .unwrap();
            traced.unmap(dom, page).unwrap();
            traced.flush_tlb().unwrap();
        }

        assert_eq!(fake.mapping_at(dom, page), None);
        assert_eq!(fake.flush_count(), 1);
        let rendered = log.text().unwrap();
        assert!(rendered.contains("[MMU  ] activate(dom=2) -> Ok(())\n"));
        assert!(rendered.contains("(RW-)) -> Ok(())\n"));
        assert!(rendered.contains("(R--)) -> Ok(())\n"));
        assert!(rendered.contains("[MMU  ] unmap(dom=2, vpage=0x8000) -> Ok(())\n"));
        assert!(rendered.contains("[MMU  ] flush_tlb -> Ok(())\n"));
    }
}
