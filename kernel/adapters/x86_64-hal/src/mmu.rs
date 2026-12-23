//! x86_64 4-level MMU (`PML4 -> PDPT -> PD -> PT`) implementing `badger-core::Mmu`,
//! TLB fence contract ([`X86TlbFence`]), deterministic [`FakeTlbFence`], and composable
//! *Elegant Objects* decorators ([`WxGuardedMmu`], [`PcidScopedMmu`], [`CountedMmu`],
//! [`SafeX86Mmu`]).
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{DomainId, FrameAddress, Mmu, PageMapping, PlatformFault, VirtualPage};

use crate::pte::{
    Cr3TlbAction, Cr3Value, PrivilegeRing, X86Pte, X86Va, ENTRIES_PER_TABLE, MAX_PCID, PAGE_BYTES,
};

/// Typed hardware PCID mode replacing boolean `pcid_enabled` flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PcidMode {
    /// Hardware 12-bit PCIDs active (`CR4.PCIDE = 1`).
    Enabled,
    /// Legacy PCID-less mode; every `CR3` reload flushes non-global TLB entries.
    Disabled,
}

/// Hardware-blind x86_64 `CR3` / `invlpg` / `invpcid` TLB fence contract (`<= 4` methods).
pub trait X86TlbFence {
    /// Writes `cr3` to activate a protection domain's PML4 + PCID.
    fn load_cr3(&mut self, cr3: Cr3Value);

    /// Invalidates a single 4 KiB TLB translation (`invlpg`).
    fn invlpg(&mut self, va: X86Va);

    /// Flushes all non-global TLB entries across all PCIDs.
    fn flush_all(&mut self);

    /// Invalidates TLB entries tagged with `pcid` (`invpcid` single-context).
    fn flush_pcid(&mut self, pcid: u16);
}

impl<F: X86TlbFence + ?Sized> X86TlbFence for &mut F {
    fn load_cr3(&mut self, cr3: Cr3Value) {
        (**self).load_cr3(cr3);
    }

    fn invlpg(&mut self, va: X86Va) {
        (**self).invlpg(va);
    }

    fn flush_all(&mut self) {
        (**self).flush_all();
    }

    fn flush_pcid(&mut self, pcid: u16) {
        (**self).flush_pcid(pcid);
    }
}

/// Deterministic fake [`X86TlbFence`] recording `CR3` loads, `invlpg`, and PCID flushes for tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeTlbFence {
    last_cr3: Option<Cr3Value>,
    cr3_loads: u64,
    invlpg_calls: u64,
    full_flushes: u64,
    pcid_flushes: u64,
}

impl FakeTlbFence {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_cr3: None,
            cr3_loads: 0,
            invlpg_calls: 0,
            full_flushes: 0,
            pcid_flushes: 0,
        }
    }

    /// Most recent `CR3` loaded via [`X86TlbFence::load_cr3`].
    #[must_use]
    pub const fn last_cr3(&self) -> Option<Cr3Value> {
        self.last_cr3
    }

    /// Total `CR3` loads observed.
    #[must_use]
    pub const fn cr3_loads(&self) -> u64 {
        self.cr3_loads
    }

    /// Total `invlpg` calls observed.
    #[must_use]
    pub const fn invlpg_calls(&self) -> u64 {
        self.invlpg_calls
    }

    /// Total full TLB flushes observed.
    #[must_use]
    pub const fn full_flushes(&self) -> u64 {
        self.full_flushes
    }

    /// Total per-PCID TLB flushes observed.
    #[must_use]
    pub const fn pcid_flushes(&self) -> u64 {
        self.pcid_flushes
    }
}

impl X86TlbFence for FakeTlbFence {
    fn load_cr3(&mut self, cr3: Cr3Value) {
        self.last_cr3 = Some(cr3);
        self.cr3_loads = self.cr3_loads.saturating_add(1);
    }

    fn invlpg(&mut self, _va: X86Va) {
        self.invlpg_calls = self.invlpg_calls.saturating_add(1);
    }

    fn flush_all(&mut self) {
        self.full_flushes = self.full_flushes.saturating_add(1);
    }

    fn flush_pcid(&mut self, _pcid: u16) {
        self.pcid_flushes = self.pcid_flushes.saturating_add(1);
    }
}

/// 4 KiB-aligned architectural 512-entry x86_64 page table (`PML4`, `PDPT`, `PD`, or `PT`).
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
pub struct X86PageTable {
    entries: [X86Pte; ENTRIES_PER_TABLE],
}

impl X86PageTable {
    /// Creates an empty page table filled with [`X86Pte::INVALID`].
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            entries: [X86Pte::INVALID; ENTRIES_PER_TABLE],
        }
    }

    /// Reads the entry at `index` (`0..512`).
    #[must_use]
    pub const fn get(&self, index: usize) -> X86Pte {
        self.entries[index]
    }

    /// Writes `pte` into slot `index`.
    pub fn set(&mut self, index: usize, pte: X86Pte) {
        self.entries[index] = pte;
    }
}

impl Default for X86PageTable {
    fn default() -> Self {
        Self::empty()
    }
}

/// Zero-heap x86_64 4-level MMU managing up to `MAX_DOMAINS` protection domains over an
/// injected page-table pool (`&'a mut [X86PageTable]`), keeping the MMU handle tiny (~64 bytes)
/// for deep decorator composition without stack copies.
pub struct X86Mmu<'a, F = FakeTlbFence, const MAX_DOMAINS: usize = 8> {
    fence: F,
    pool_phys_base: u64,
    pcid_mode: PcidMode,
    tables: &'a mut [X86PageTable],
    next_table: usize,
    domain_pml4: [Option<usize>; MAX_DOMAINS],
    active_domain: DomainId,
}

impl<'a, F, const MAX_DOMAINS: usize> X86Mmu<'a, F, MAX_DOMAINS> {
    /// Primary code-free constructor binding `fence`, `pool_phys_base`, `pcid_mode`, and `tables`.
    #[must_use]
    pub const fn with_pcid(
        fence: F,
        pool_phys_base: u64,
        pcid_mode: PcidMode,
        tables: &'a mut [X86PageTable],
    ) -> Self {
        Self {
            fence,
            pool_phys_base,
            pcid_mode,
            tables,
            next_table: 0,
            domain_pml4: [None; MAX_DOMAINS],
            active_domain: DomainId::KERNEL,
        }
    }

    /// Secondary constructor enabling 12-bit hardware PCID support.
    #[must_use]
    pub const fn new(fence: F, pool_phys_base: u64, tables: &'a mut [X86PageTable]) -> Self {
        Self::with_pcid(fence, pool_phys_base, PcidMode::Enabled, tables)
    }

    /// Borrows the underlying [`X86TlbFence`].
    #[must_use]
    pub const fn fence(&self) -> &F {
        &self.fence
    }

    /// Returns the currently active [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active_domain
    }

    /// Returns the number of allocated 4 KiB page tables in the pool.
    #[must_use]
    pub const fn allocated_tables(&self) -> usize {
        self.next_table
    }

    /// Translates `(domain, page)` through the 4-level hierarchy, returning the leaf [`X86Pte`].
    #[must_use]
    pub fn lookup(&self, domain: DomainId, page: VirtualPage) -> Option<X86Pte> {
        let dom_idx = usize::from(domain.raw());
        let pml4_slot = (*self.domain_pml4.get(dom_idx)?)?;
        let va = X86Va::from_user_page(page)?;

        let pdpt_slot = self.child_slot(pml4_slot, va.pml4_index())?;
        let pd_slot = self.child_slot(pdpt_slot, va.pdpt_index())?;
        let pt_slot = self.child_slot(pd_slot, va.pd_index())?;
        let leaf = self.tables[pt_slot].get(va.pt_index());
        if leaf.is_present() {
            Some(leaf)
        } else {
            None
        }
    }

    fn table_phys(&self, slot: usize) -> Option<FrameAddress> {
        let addr = self
            .pool_phys_base
            .checked_add((slot as u64).checked_mul(PAGE_BYTES)?)?;
        FrameAddress::from_aligned(addr)
    }

    fn slot_from_phys(&self, phys: u64) -> Option<usize> {
        let delta = phys.checked_sub(self.pool_phys_base)?;
        if delta % PAGE_BYTES != 0 {
            return None;
        }
        let slot = (delta / PAGE_BYTES) as usize;
        if slot < self.next_table {
            Some(slot)
        } else {
            None
        }
    }

    fn child_slot(&self, parent_slot: usize, entry_idx: usize) -> Option<usize> {
        let pte = self.tables[parent_slot].get(entry_idx);
        let frame = pte.frame()?;
        self.slot_from_phys(frame.raw())
    }

    fn alloc_table(&mut self) -> Result<usize, PlatformFault> {
        if self.next_table >= self.tables.len() {
            return Err(PlatformFault::PageTableExhausted);
        }
        let slot = self.next_table;
        self.next_table += 1;
        self.tables[slot] = X86PageTable::empty();
        Ok(slot)
    }

    fn ensure_domain_pml4(&mut self, domain: DomainId) -> Result<usize, PlatformFault> {
        let dom_idx = usize::from(domain.raw());
        if dom_idx >= MAX_DOMAINS {
            return Err(PlatformFault::InvalidDomain);
        }
        if let Some(slot) = self.domain_pml4[dom_idx] {
            return Ok(slot);
        }
        let slot = self.alloc_table()?;
        self.domain_pml4[dom_idx] = Some(slot);
        Ok(slot)
    }

    fn ensure_child(
        &mut self,
        parent_slot: usize,
        entry_idx: usize,
        ring: PrivilegeRing,
    ) -> Result<usize, PlatformFault> {
        if let Some(existing) = self.child_slot(parent_slot, entry_idx) {
            return Ok(existing);
        }
        let child_slot = self.alloc_table()?;
        let child_phys = self
            .table_phys(child_slot)
            .ok_or(PlatformFault::PageTableExhausted)?;
        self.tables[parent_slot].set(entry_idx, X86Pte::branch(child_phys, ring));
        Ok(child_slot)
    }

    const fn pcid_for(&self, domain: DomainId) -> u16 {
        match self.pcid_mode {
            PcidMode::Enabled => {
                let raw = domain.raw();
                if raw > MAX_PCID {
                    0
                } else {
                    raw
                }
            }
            PcidMode::Disabled => 0,
        }
    }
}

impl<F: X86TlbFence, const MAX_DOMAINS: usize> Mmu for X86Mmu<'_, F, MAX_DOMAINS> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        let pml4_slot = self.ensure_domain_pml4(domain)?;
        let pml4_phys = self
            .table_phys(pml4_slot)
            .ok_or(PlatformFault::PageTableExhausted)?;
        let pcid = self.pcid_for(domain);
        let action = match self.pcid_mode {
            PcidMode::Enabled => Cr3TlbAction::PreservePcid,
            PcidMode::Disabled => Cr3TlbAction::FlushOnLoad,
        };
        let cr3 = Cr3Value::new(pml4_phys, pcid, action).ok_or(PlatformFault::InvalidDomain)?;
        self.fence.load_cr3(cr3);
        self.active_domain = domain;
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.page().is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        let va =
            X86Va::from_user_page(mapping.page()).ok_or(PlatformFault::InvalidVirtualAddress)?;
        let ring = if mapping.domain() == DomainId::KERNEL {
            PrivilegeRing::KernelRing0
        } else {
            PrivilegeRing::UserRing3
        };
        let pml4_slot = self.ensure_domain_pml4(mapping.domain())?;
        let pdpt_slot = self.ensure_child(pml4_slot, va.pml4_index(), ring)?;
        let pd_slot = self.ensure_child(pdpt_slot, va.pdpt_index(), ring)?;
        let pt_slot = self.ensure_child(pd_slot, va.pd_index(), ring)?;

        let leaf = X86Pte::leaf(mapping.frame(), mapping.access(), ring);
        self.tables[pt_slot].set(va.pt_index(), leaf);
        self.fence.invlpg(va);
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        let va = X86Va::from_user_page(page).ok_or(PlatformFault::InvalidVirtualAddress)?;
        let dom_idx = usize::from(domain.raw());
        let pml4_slot = self
            .domain_pml4
            .get(dom_idx)
            .copied()
            .flatten()
            .ok_or(PlatformFault::NotMapped)?;
        let pdpt_slot = self
            .child_slot(pml4_slot, va.pml4_index())
            .ok_or(PlatformFault::NotMapped)?;
        let pd_slot = self
            .child_slot(pdpt_slot, va.pdpt_index())
            .ok_or(PlatformFault::NotMapped)?;
        let pt_slot = self
            .child_slot(pd_slot, va.pd_index())
            .ok_or(PlatformFault::NotMapped)?;

        if !self.tables[pt_slot].get(va.pt_index()).is_present() {
            return Err(PlatformFault::NotMapped);
        }
        self.tables[pt_slot].set(va.pt_index(), X86Pte::INVALID);
        self.fence.invlpg(va);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        match self.pcid_mode {
            PcidMode::Enabled => self.fence.flush_pcid(self.pcid_for(self.active_domain)),
            PcidMode::Disabled => self.fence.flush_all(),
        }
        Ok(())
    }
}

/// [`Mmu`] decorator enforcing canonical lower-half user addresses, non-null guard pages,
/// and strict `W^X` verification before delegating to `origin`.
pub struct WxGuardedMmu<M> {
    origin: M,
}

impl<M> WxGuardedMmu<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped [`Mmu`].
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }
}

impl<M: Mmu> Mmu for WxGuardedMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.page().is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        if X86Va::from_user_page(mapping.page()).is_none() {
            return Err(PlatformFault::InvalidVirtualAddress);
        }
        let ring = if mapping.domain() == DomainId::KERNEL {
            PrivilegeRing::KernelRing0
        } else {
            PrivilegeRing::UserRing3
        };
        let pte = X86Pte::leaf(mapping.frame(), mapping.access(), ring);
        if pte.is_writable() && pte.is_executable() {
            return Err(PlatformFault::InvalidVirtualAddress);
        }
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        if X86Va::from_user_page(page).is_none() {
            return Err(PlatformFault::InvalidVirtualAddress);
        }
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// [`Mmu`] decorator enforcing 12-bit PCID range bounds and eliding redundant domain activations.
pub struct PcidScopedMmu<M> {
    origin: M,
    active: Option<DomainId>,
    elided_switches: u64,
}

impl<M> PcidScopedMmu<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self {
            origin,
            active: None,
            elided_switches: 0,
        }
    }

    /// Number of redundant `activate` calls elided because the domain was already active.
    #[must_use]
    pub const fn elided_switches(&self) -> u64 {
        self.elided_switches
    }

    /// Borrows the wrapped [`Mmu`].
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }
}

impl<M: Mmu> Mmu for PcidScopedMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        if domain.raw() > MAX_PCID {
            return Err(PlatformFault::InvalidDomain);
        }
        if self.active == Some(domain) {
            self.elided_switches = self.elided_switches.saturating_add(1);
            return Ok(());
        }
        self.origin.activate(domain)?;
        self.active = Some(domain);
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.domain().raw() > MAX_PCID {
            return Err(PlatformFault::InvalidDomain);
        }
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        if domain.raw() > MAX_PCID {
            return Err(PlatformFault::InvalidDomain);
        }
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// [`Mmu`] decorator counting mappings, unmappings, domain activations, and TLB flushes.
pub struct CountedMmu<M> {
    origin: M,
    activations: u64,
    maps: u64,
    unmaps: u64,
    flushes: u64,
}

impl<M> CountedMmu<M> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self {
            origin,
            activations: 0,
            maps: 0,
            unmaps: 0,
            flushes: 0,
        }
    }

    /// Total domain activations forwarded.
    #[must_use]
    pub const fn activations(&self) -> u64 {
        self.activations
    }

    /// Total page mappings forwarded.
    #[must_use]
    pub const fn maps(&self) -> u64 {
        self.maps
    }

    /// Total page unmappings forwarded.
    #[must_use]
    pub const fn unmaps(&self) -> u64 {
        self.unmaps
    }

    /// Total TLB flushes forwarded.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Borrows the wrapped [`Mmu`].
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }
}

impl<M: Mmu> Mmu for CountedMmu<M> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.origin.activate(domain)?;
        self.activations = self.activations.saturating_add(1);
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.origin.map(mapping)?;
        self.maps = self.maps.saturating_add(1);
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.origin.unmap(domain, page)?;
        self.unmaps = self.unmaps.saturating_add(1);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()?;
        self.flushes = self.flushes.saturating_add(1);
        Ok(())
    }
}

/// Convenience envelope composing [`PcidScopedMmu`] + [`WxGuardedMmu`].
pub struct SafeX86Mmu<M> {
    inner: PcidScopedMmu<WxGuardedMmu<M>>,
}

impl<M> SafeX86Mmu<M> {
    const fn from_inner(inner: PcidScopedMmu<WxGuardedMmu<M>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `origin` in `PcidScopedMmu(WxGuardedMmu(origin))`.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self::from_inner(PcidScopedMmu::new(WxGuardedMmu::new(origin)))
    }

    /// Borrows the innermost [`Mmu`].
    #[must_use]
    pub const fn mmu(&self) -> &M {
        self.inner.inner().inner()
    }
}

impl<M: Mmu> Mmu for SafeX86Mmu<M> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use badger_core::PageAccess;

    #[test]
    fn x86_4level_mmu_maps_translates_unmaps_and_tags_cr3_with_pcid() {
        let mut pool = [X86PageTable::empty(); 16];
        let mut raw = X86Mmu::<FakeTlbFence, 8>::new(FakeTlbFence::new(), 0x0010_0000, &mut pool);
        let dom = DomainId::new(3);
        let page = VirtualPage::from_aligned(0x0040_1000).unwrap();
        let frame = FrameAddress::from_aligned(0x0080_2000).unwrap();

        {
            let mut guarded = SafeX86Mmu::new(&mut raw as &mut dyn Mmu);
            let mut safe = CountedMmu::new(&mut guarded as &mut dyn Mmu);
            safe.activate(dom).unwrap();
            safe.activate(dom).unwrap(); // elided by PcidScopedMmu
            safe.map(PageMapping::new(dom, page, frame, PageAccess::ReadWrite))
                .unwrap();
        }

        let pte = raw.lookup(dom, page).unwrap();
        assert_eq!(pte.frame(), Some(frame));
        assert!(pte.is_writable() && !pte.is_executable() && pte.is_user());

        let cr3 = raw.fence().last_cr3().unwrap();
        assert_eq!(cr3.pcid(), 3);
        assert!(cr3.preserves_tlb());
        assert_eq!(raw.fence().cr3_loads(), 1);

        {
            let mut guarded = SafeX86Mmu::new(&mut raw as &mut dyn Mmu);
            let mut safe = CountedMmu::new(&mut guarded as &mut dyn Mmu);
            safe.unmap(dom, page).unwrap();
            safe.flush_tlb().unwrap();
        }
        assert!(raw.lookup(dom, page).is_none());
        assert_eq!(raw.fence().pcid_flushes(), 1);
    }

    #[test]
    fn wx_guarded_mmu_rejects_null_and_higher_half_user_pages() {
        let mut pool = [X86PageTable::empty(); 8];
        let mmu = X86Mmu::<FakeTlbFence, 4>::new(FakeTlbFence::new(), 0x0010_0000, &mut pool);
        let mut guarded = SafeX86Mmu::new(mmu);
        let dom = DomainId::new(1);
        let frame = FrameAddress::from_aligned(0x0020_0000).unwrap();

        assert_eq!(
            guarded.map(PageMapping::new(
                dom,
                VirtualPage::NULL,
                frame,
                PageAccess::ReadOnly
            )),
            Err(PlatformFault::NullPageForbidden)
        );
        let kernel_va = VirtualPage::from_aligned(0xFFFF_8000_0000_1000).unwrap();
        assert_eq!(
            guarded.map(PageMapping::new(
                dom,
                kernel_va,
                frame,
                PageAccess::ReadOnly
            )),
            Err(PlatformFault::InvalidVirtualAddress)
        );
    }
}
