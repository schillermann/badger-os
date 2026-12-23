//! RISC-V **Sv39** 3-level MMU implementing [`badger_core::Mmu`] with composable
//! *Elegant Objects* decorators ([`WxGuardedMmu`], [`AsidScopedMmu`], [`CountedMmu`],
//! [`SafeSv39Mmu`]) and a deterministic [`FakeTlbFence`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{DomainId, FrameAddress, Mmu, PageMapping, PlatformFault, VirtualPage};

use crate::pte::{SatpValue, Sv39Pte, Sv39Va, ENTRIES_PER_TABLE, PAGE_BYTES};

/// Hardware TLB and `satp` activation contract (`<= 4` methods per *Elegant Objects* §3.1).
pub trait TlbFence {
    /// Installs `satp` into the processor's `satp` CSR and synchronizes translation caches.
    fn activate_satp(&mut self, satp: SatpValue);

    /// Invalidates cached translations for a single virtual address (`sfence.vma va, asid`).
    fn flush_page(&mut self, domain: DomainId, page: VirtualPage);

    /// Invalidates all non-global TLB entries (`sfence.vma zero, zero`).
    fn flush_all(&mut self);
}

impl<T: TlbFence + ?Sized> TlbFence for &mut T {
    fn activate_satp(&mut self, satp: SatpValue) {
        (**self).activate_satp(satp);
    }

    fn flush_page(&mut self, domain: DomainId, page: VirtualPage) {
        (**self).flush_page(domain, page);
    }

    fn flush_all(&mut self) {
        (**self).flush_all();
    }
}

/// Deterministic fake [`TlbFence`] recording `satp` activations and TLB shootdowns for host tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeTlbFence {
    last_satp: SatpValue,
    activations: u64,
    page_flushes: u64,
    full_flushes: u64,
}

impl FakeTlbFence {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            last_satp: SatpValue::BARE,
            activations: 0,
            page_flushes: 0,
            full_flushes: 0,
        }
    }

    /// Most recently activated [`SatpValue`].
    #[must_use]
    pub const fn last_satp(&self) -> SatpValue {
        self.last_satp
    }

    /// Number of `satp` domain activations observed.
    #[must_use]
    pub const fn activations(&self) -> u64 {
        self.activations
    }

    /// Number of single-page `sfence.vma` shootdowns observed.
    #[must_use]
    pub const fn page_flushes(&self) -> u64 {
        self.page_flushes
    }

    /// Number of full `sfence.vma` shootdowns observed.
    #[must_use]
    pub const fn full_flushes(&self) -> u64 {
        self.full_flushes
    }
}

impl TlbFence for FakeTlbFence {
    fn activate_satp(&mut self, satp: SatpValue) {
        self.last_satp = satp;
        self.activations = self.activations.saturating_add(1);
    }

    fn flush_page(&mut self, _domain: DomainId, _page: VirtualPage) {
        self.page_flushes = self.page_flushes.saturating_add(1);
    }

    fn flush_all(&mut self) {
        self.full_flushes = self.full_flushes.saturating_add(1);
    }
}

/// 4 KiB-aligned Sv39 page table holding 512 [`Sv39Pte`] entries.
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
pub struct Sv39Table {
    entries: [Sv39Pte; ENTRIES_PER_TABLE],
}

impl Sv39Table {
    /// Zeroed page table with all 512 entries invalid.
    pub const EMPTY: Self = Self {
        entries: [Sv39Pte::EMPTY; ENTRIES_PER_TABLE],
    };

    /// Reads the entry at `index` (`0..512`).
    #[must_use]
    pub const fn get(&self, index: usize) -> Sv39Pte {
        self.entries[index]
    }

    /// Writes `pte` at `index` (`0..512`).
    pub fn set(&mut self, index: usize, pte: Sv39Pte) {
        self.entries[index] = pte;
    }

    /// Copies the upper-half kernel L2 entries (`256..512`) from `kernel_root` so S-mode traps
    /// always remain mapped while a user domain is active.
    pub fn share_kernel_half_from(&mut self, kernel_root: &Self) {
        let mut i = 256;
        while i < ENTRIES_PER_TABLE {
            self.entries[i] = kernel_root.entries[i];
            i += 1;
        }
    }
}

/// Fixed-capacity Sv39 3-level MMU managing up to `MAX_DOMAINS` user protection domains over
/// `POOL_TABLES` 4 KiB page-table frames (zero heap, `#![forbid(unsafe_code)]`).
pub struct Sv39Mmu<F, const MAX_DOMAINS: usize, const POOL_TABLES: usize> {
    fence: F,
    pool_phys_base: u64,
    tables: [Sv39Table; POOL_TABLES],
    next_free_table: usize,
    domain_roots: [Option<usize>; MAX_DOMAINS],
    kernel_root_idx: usize,
    active_domain: DomainId,
}

impl<F, const MAX_DOMAINS: usize, const POOL_TABLES: usize> Sv39Mmu<F, MAX_DOMAINS, POOL_TABLES> {
    /// Constructs an Sv39 MMU whose internal `tables` array resides at 4 KiB-aligned physical
    /// address `pool_phys_base`. Table index `0` is reserved as the supervisor kernel root L2.
    ///
    /// # Panics
    /// Panics if `POOL_TABLES == 0`, `MAX_DOMAINS == 0`, or `pool_phys_base` is not 4 KiB aligned.
    #[must_use]
    pub const fn new(fence: F, pool_phys_base: u64) -> Self {
        assert!(POOL_TABLES > 0, "Sv39Mmu requires at least 1 page table");
        assert!(MAX_DOMAINS > 0, "Sv39Mmu requires at least 1 domain slot");
        assert!(
            pool_phys_base.is_multiple_of(PAGE_BYTES),
            "Sv39Mmu pool physical base must be 4 KiB aligned"
        );
        Self {
            fence,
            pool_phys_base,
            tables: [Sv39Table::EMPTY; POOL_TABLES],
            next_free_table: 1,
            domain_roots: [None; MAX_DOMAINS],
            kernel_root_idx: 0,
            active_domain: DomainId::KERNEL,
        }
    }

    /// Borrows the underlying [`TlbFence`].
    #[must_use]
    pub const fn fence(&self) -> &F {
        &self.fence
    }

    /// Mutably borrows the kernel root L2 table (index `0`) so early boot can install higher-half
    /// kernel mappings before spawning user domains.
    pub fn kernel_root_mut(&mut self) -> &mut Sv39Table {
        &mut self.tables[self.kernel_root_idx]
    }

    /// Returns the virtual address of `tables[0]` so bare-metal adapters can compute its exact
    /// physical base address before activating `satp`.
    #[must_use]
    pub fn tables_virt_addr(&self) -> usize {
        core::ptr::from_ref(&self.tables[0]) as usize
    }

    /// Updates `pool_phys_base` to the actual 4 KiB-aligned physical address of `self.tables[0]`
    /// after placement in memory, before any domain tables are allocated.
    ///
    /// # Panics
    /// Panics if `phys_base` is not 4 KiB aligned or if child tables were already allocated.
    pub fn rebind_pool_phys_base(&mut self, phys_base: u64) {
        assert!(
            phys_base.is_multiple_of(PAGE_BYTES),
            "Sv39Mmu pool physical base must be 4 KiB aligned"
        );
        assert!(
            self.next_free_table == 1,
            "cannot rebind Sv39Mmu pool_phys_base after allocating child tables"
        );
        self.pool_phys_base = phys_base;
    }

    /// Installs a 1 GiB supervisor megapage entry at higher-half L2 index `vpn2` (`256..512`).
    ///
    /// Returns `false` if `vpn2 < 256 || vpn2 >= 512` or `phys_1gib_base` is not 1 GiB aligned.
    pub fn install_kernel_megapage(
        &mut self,
        vpn2: usize,
        phys_1gib_base: u64,
        access: badger_core::PageAccess,
    ) -> bool {
        if !(256..ENTRIES_PER_TABLE).contains(&vpn2) {
            return false;
        }
        let Some(pte) = Sv39Pte::kernel_megapage(phys_1gib_base, access) else {
            return false;
        };
        self.tables[self.kernel_root_idx].set(vpn2, pte);
        true
    }

    /// Returns the active [`DomainId`].
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active_domain
    }

    /// Translates `(domain, page)` by walking L2 -> L1 -> L0, returning the leaf [`Sv39Pte`] if mapped.
    #[must_use]
    pub fn translate(&self, domain: DomainId, page: VirtualPage) -> Option<Sv39Pte> {
        let va = Sv39Va::user_page(page)?;
        let slot = usize::from(domain.raw());
        let l2_idx = (*self.domain_roots.get(slot)?)?;
        let l1_idx = self.branch_target_index(self.tables[l2_idx].get(va.vpn2()))?;
        let l0_idx = self.branch_target_index(self.tables[l1_idx].get(va.vpn1()))?;
        let leaf = self.tables[l0_idx].get(va.vpn0());
        if leaf.is_leaf() {
            Some(leaf)
        } else {
            None
        }
    }

    fn table_phys(&self, index: usize) -> FrameAddress {
        let phys = self.pool_phys_base + (index as u64) * PAGE_BYTES;
        FrameAddress::from_aligned(phys).expect("pool_phys_base is 4 KiB aligned")
    }

    fn branch_target_index(&self, pte: Sv39Pte) -> Option<usize> {
        if !pte.is_branch() {
            return None;
        }
        let phys = pte.frame()?.raw();
        let offset = phys.checked_sub(self.pool_phys_base)?;
        let idx = usize::try_from(offset / PAGE_BYTES).ok()?;
        if idx < self.next_free_table {
            Some(idx)
        } else {
            None
        }
    }

    fn alloc_table(&mut self) -> Result<usize, PlatformFault> {
        if self.next_free_table >= POOL_TABLES {
            return Err(PlatformFault::PageTableExhausted);
        }
        let idx = self.next_free_table;
        self.next_free_table += 1;
        self.tables[idx] = Sv39Table::EMPTY;
        Ok(idx)
    }

    fn ensure_domain_root(&mut self, domain: DomainId) -> Result<usize, PlatformFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            return Ok(self.kernel_root_idx);
        }
        let slot = usize::from(domain.raw());
        if slot >= MAX_DOMAINS {
            return Err(PlatformFault::InvalidDomain);
        }
        if let Some(root_idx) = self.domain_roots[slot] {
            return Ok(root_idx);
        }
        let root_idx = self.alloc_table()?;
        let kernel_root = self.tables[self.kernel_root_idx];
        self.tables[root_idx].share_kernel_half_from(&kernel_root);
        self.domain_roots[slot] = Some(root_idx);
        Ok(root_idx)
    }

    fn ensure_child_table(
        &mut self,
        parent_idx: usize,
        entry: usize,
    ) -> Result<usize, PlatformFault> {
        let existing = self.tables[parent_idx].get(entry);
        if let Some(child_idx) = self.branch_target_index(existing) {
            return Ok(child_idx);
        }
        let child_idx = self.alloc_table()?;
        let child_phys = self.table_phys(child_idx);
        self.tables[parent_idx].set(entry, Sv39Pte::branch(child_phys));
        Ok(child_idx)
    }
}

impl<F: TlbFence, const MAX_DOMAINS: usize, const POOL_TABLES: usize> Mmu
    for Sv39Mmu<F, MAX_DOMAINS, POOL_TABLES>
{
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        let root_idx = self.ensure_domain_root(domain)?;
        let root_phys = self.table_phys(root_idx);
        self.active_domain = domain;
        self.fence.activate_satp(SatpValue::sv39(domain, root_phys));
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        if mapping.page().is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        let va = Sv39Va::user_page(mapping.page()).ok_or(PlatformFault::InvalidVirtualAddress)?;
        if mapping.domain().raw() == DomainId::KERNEL.raw() {
            return Err(PlatformFault::InvalidDomain);
        }
        let l2_idx = self.ensure_domain_root(mapping.domain())?;
        let l1_idx = self.ensure_child_table(l2_idx, va.vpn2())?;
        let l0_idx = self.ensure_child_table(l1_idx, va.vpn1())?;
        let leaf = Sv39Pte::user_leaf(mapping.frame(), mapping.access());
        self.tables[l0_idx].set(va.vpn0(), leaf);
        self.fence.flush_page(mapping.domain(), mapping.page());
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        let va = Sv39Va::user_page(page).ok_or(PlatformFault::InvalidVirtualAddress)?;
        let slot = usize::from(domain.raw());
        let l2_idx = self
            .domain_roots
            .get(slot)
            .copied()
            .flatten()
            .ok_or(PlatformFault::NotMapped)?;
        let l1_idx = self
            .branch_target_index(self.tables[l2_idx].get(va.vpn2()))
            .ok_or(PlatformFault::NotMapped)?;
        let l0_idx = self
            .branch_target_index(self.tables[l1_idx].get(va.vpn1()))
            .ok_or(PlatformFault::NotMapped)?;
        if !self.tables[l0_idx].get(va.vpn0()).is_leaf() {
            return Err(PlatformFault::NotMapped);
        }
        self.tables[l0_idx].set(va.vpn0(), Sv39Pte::EMPTY);
        self.fence.flush_page(domain, page);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.fence.flush_all();
        Ok(())
    }
}

/// [`Mmu`] decorator enforcing canonical Sv39 user virtual-address bounds and non-null guard page
/// before delegating to the wrapped `origin` MMU (defense-in-depth).
#[derive(Clone, Copy, Debug)]
pub struct WxGuardedMmu<M> {
    origin: M,
}

impl<M> WxGuardedMmu<M> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self { origin }
    }

    /// Borrows the wrapped MMU.
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }

    /// Mutably borrows the wrapped MMU.
    pub fn inner_mut(&mut self) -> &mut M {
        &mut self.origin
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
        if Sv39Va::user_page(mapping.page()).is_none() {
            return Err(PlatformFault::InvalidVirtualAddress);
        }
        let candidate = Sv39Pte::user_leaf(mapping.frame(), mapping.access());
        if candidate.violates_wx() {
            return Err(PlatformFault::FrameAliasForbidden);
        }
        self.origin.map(mapping)
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        if Sv39Va::user_page(page).is_none() {
            return Err(PlatformFault::InvalidVirtualAddress);
        }
        self.origin.unmap(domain, page)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.origin.flush_tlb()
    }
}

/// [`Mmu`] decorator enforcing a strict hardware ASID ceiling (`domain.raw() <= max_asid`).
#[derive(Clone, Copy, Debug)]
pub struct AsidScopedMmu<M> {
    origin: M,
    max_asid: u16,
}

impl<M> AsidScopedMmu<M> {
    /// Code-free primary constructor bounding `origin` to ASIDs `0..=max_asid`.
    #[must_use]
    pub const fn new(origin: M, max_asid: u16) -> Self {
        Self { origin, max_asid }
    }

    /// Borrows the wrapped MMU.
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }

    /// Mutably borrows the wrapped MMU.
    pub fn inner_mut(&mut self) -> &mut M {
        &mut self.origin
    }

    const fn check_domain(&self, domain: DomainId) -> Result<(), PlatformFault> {
        if domain.raw() > self.max_asid {
            Err(PlatformFault::InvalidDomain)
        } else {
            Ok(())
        }
    }
}

impl<M: Mmu> Mmu for AsidScopedMmu<M> {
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

/// [`Mmu`] telemetry decorator counting successful `map`, `unmap`, `activate`, and `flush_tlb` calls.
#[derive(Clone, Copy, Debug)]
pub struct CountedMmu<M> {
    origin: M,
    maps: u64,
    unmaps: u64,
    activations: u64,
    flushes: u64,
}

impl<M> CountedMmu<M> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: M) -> Self {
        Self {
            origin,
            maps: 0,
            unmaps: 0,
            activations: 0,
            flushes: 0,
        }
    }

    /// Total successful page mappings installed.
    #[must_use]
    pub const fn maps(&self) -> u64 {
        self.maps
    }

    /// Total successful page unmappings performed.
    #[must_use]
    pub const fn unmaps(&self) -> u64 {
        self.unmaps
    }

    /// Total domain activations (`satp` switches).
    #[must_use]
    pub const fn activations(&self) -> u64 {
        self.activations
    }

    /// Total explicit full TLB flushes.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Borrows the wrapped MMU.
    #[must_use]
    pub const fn inner(&self) -> &M {
        &self.origin
    }

    /// Mutably borrows the wrapped MMU.
    pub fn inner_mut(&mut self) -> &mut M {
        &mut self.origin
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

/// Composed Sv39 MMU envelope (`WxGuardedMmu<AsidScopedMmu<M>>`) enforcing both canonical `W^X`
/// invariants and hardware ASID ceiling before delegating to the concrete Sv39 page walker.
#[derive(Clone, Copy, Debug)]
pub struct SafeSv39Mmu<M> {
    inner: WxGuardedMmu<AsidScopedMmu<M>>,
}

impl<M> SafeSv39Mmu<M> {
    const fn from_inner(inner: WxGuardedMmu<AsidScopedMmu<M>>) -> Self {
        Self { inner }
    }

    /// Secondary constructor composing `WxGuardedMmu` over `AsidScopedMmu` for `max_asid`.
    #[must_use]
    pub const fn new(origin: M, max_asid: u16) -> Self {
        Self::from_inner(WxGuardedMmu::new(AsidScopedMmu::new(origin, max_asid)))
    }

    /// Borrows the innermost concrete MMU.
    #[must_use]
    pub const fn inner(&self) -> &M {
        self.inner.inner().inner()
    }

    /// Mutably borrows the innermost concrete MMU.
    pub fn inner_mut(&mut self) -> &mut M {
        self.inner.inner_mut().inner_mut()
    }
}

impl<M: Mmu> Mmu for SafeSv39Mmu<M> {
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
    use crate::pte::SV39_USER_VA_LIMIT;
    use badger_core::PageAccess;

    #[test]
    fn sv39_mmu_maps_translates_activates_and_unmaps_with_decorators() {
        let mut raw = Sv39Mmu::<FakeTlbFence, 8, 16>::new(FakeTlbFence::new(), 0x8040_0000);
        let domain = DomainId::new(2);
        let page = VirtualPage::from_aligned(0x0040_0000).unwrap();
        let frame = FrameAddress::from_aligned(0x8050_0000).unwrap();

        let (maps, activations) = {
            let mut safe = SafeSv39Mmu::new(&mut raw as &mut dyn Mmu, 7);
            let mut mmu = CountedMmu::new(&mut safe as &mut dyn Mmu);
            mmu.map(PageMapping::new(
                domain,
                page,
                frame,
                PageAccess::ReadExecute,
            ))
            .unwrap();
            mmu.activate(domain).unwrap();
            (mmu.maps(), mmu.activations())
        };

        let pte = raw.translate(domain, page).unwrap();
        assert_eq!(pte.frame(), Some(frame));
        assert!(!pte.violates_wx());
        assert_eq!(maps, 1);
        assert_eq!(activations, 1);
        assert_eq!(raw.fence().last_satp().asid(), 2);

        let unmaps = {
            let mut safe = SafeSv39Mmu::new(&mut raw as &mut dyn Mmu, 7);
            let mut mmu = CountedMmu::new(&mut safe as &mut dyn Mmu);
            mmu.unmap(domain, page).unwrap();
            mmu.unmaps()
        };
        assert!(raw.translate(domain, page).is_none());
        assert_eq!(unmaps, 1);
    }

    #[test]
    fn safe_sv39_mmu_rejects_null_non_user_va_and_out_of_range_asid() {
        let raw = Sv39Mmu::<FakeTlbFence, 8, 16>::new(FakeTlbFence::new(), 0x8040_0000);
        let mut mmu = SafeSv39Mmu::new(raw, 4);
        let frame = FrameAddress::from_aligned(0x8050_0000).unwrap();

        assert_eq!(
            mmu.map(PageMapping::new(
                DomainId::new(1),
                VirtualPage::from_aligned(0).unwrap(),
                frame,
                PageAccess::ReadOnly,
            )),
            Err(PlatformFault::NullPageForbidden)
        );
        assert_eq!(
            mmu.map(PageMapping::new(
                DomainId::new(1),
                VirtualPage::from_aligned(SV39_USER_VA_LIMIT).unwrap(),
                frame,
                PageAccess::ReadOnly,
            )),
            Err(PlatformFault::InvalidVirtualAddress)
        );
        assert_eq!(
            mmu.activate(DomainId::new(5)),
            Err(PlatformFault::InvalidDomain)
        );
    }
}
