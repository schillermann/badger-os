use badger_core::{
    Console, ContiguousFramePool, DomainId, FrameAddress, FramePool, FrameSpan, Mmu, PageAccess,
    PageMapping, PlatformFault, QuotaFramePool, SafeMmu, Scribe, TaggedConsole, VirtualPage,
};

use crate::mmio::MmioRegion;
use crate::pte::{LeafPageEntry, TableEntry, TableLevel, TableRealm, TableWalkIndices};

const KERNEL_VA_OFFSET: u64 = 0xffff_0000_0000_0000;
const USER_VA_CEILING: u64 = 0x0000_ffff_ffff_f000;
const KERNEL_VA_FLOOR: u64 = 0xffff_0000_0000_0000;

const PAGE_BYTES: usize = 4096;
const ENTRIES_PER_TABLE: usize = 512;
const MAX_AARCH64_DOMAINS: usize = 64;

const MAIR_ATTR_VALUE: u64 = 0x0000_0000_0000_00ff;
const TCR_BASE_4K_48BIT: u64 = 0xb510_3510;
const TCR_EPD0_DISABLE: u64 = 1 << 7;
const TCR_ASID_16BIT: u64 = 1 << 36;
const SCTLR_WXN_ENABLE: u64 = 1 << 19;

const TLBI_VA_PAGE_MASK: u64 = 0x0000_0fff_ffff_ffff;
const PAR_FAULT_BIT: u64 = 1;
const PAR_PA_MASK: u64 = 0x0000_ffff_ffff_f000;

extern "C" {
    static __rx_start: u8;
    static __rx_end: u8;
    static __ro_start: u8;
    static __ro_end: u8;
    static __rw_data_start: u8;
    static __rw_data_end: u8;
    static __stack_guard_start: u8;
    static __stack_guard_end: u8;
    static __rw_arena_start: u8;
    static __rw_arena_end: u8;
    static __pt_arena_start: u8;
    static __pt_arena_end: u8;
    static __free_ram_virt_start: u8;
}

/// Bounded higher-half page-table frame arena backed by a [`FramePool`].
struct PageTableArena<P> {
    span: FrameSpan,
    virt_offset: u64,
    claimed: usize,
    pool: P,
}

impl<P> PageTableArena<P> {
    const fn from_parts(span: FrameSpan, virt_offset: u64, claimed: usize, pool: P) -> Self {
        Self {
            span,
            virt_offset,
            claimed,
            pool,
        }
    }

    const fn new(span: FrameSpan, virt_offset: u64, pool: P) -> Self {
        Self::from_parts(span, virt_offset, 0, pool)
    }

    const fn claimed(&self) -> usize {
        self.claimed
    }

    fn slot_ptr(&self, table: FrameAddress, index: usize) -> *mut u64 {
        assert!(
            self.span.contains(table),
            "page-table frame lies outside dedicated PT arena"
        );
        assert!(index < ENTRIES_PER_TABLE, "page-table slot out of bounds");
        let base_vaddr = (table.raw() + self.virt_offset) as usize;
        (base_vaddr + index * core::mem::size_of::<u64>()) as *mut u64
    }

    fn read_slot(&self, table: FrameAddress, index: usize) -> u64 {
        let ptr = self.slot_ptr(table, index).cast_const();
        // SAFETY: `slot_ptr` verifies `table` belongs to the higher-half `RW-` mapped PT arena
        // and `index < 512`, guaranteeing an aligned, valid `u64` descriptor address.
        unsafe { core::ptr::read_volatile(ptr) }
    }

    fn write_slot(&mut self, table: FrameAddress, index: usize, raw: u64) {
        let ptr = self.slot_ptr(table, index);
        // SAFETY: `slot_ptr` verifies `table` belongs to the higher-half `RW-` mapped PT arena
        // and `index < 512`; single-core `EL1` owns exclusive write access to all page tables.
        unsafe { core::ptr::write_volatile(ptr, raw) }
    }
}

impl<P: FramePool> PageTableArena<P> {
    fn acquire_zeroed_table(&mut self) -> Result<FrameAddress, PlatformFault> {
        let frame = self
            .pool
            .acquire()
            .map_err(|_| PlatformFault::PageTableExhausted)?;
        self.claimed = self.claimed.saturating_add(1);
        for idx in 0..ENTRIES_PER_TABLE {
            self.write_slot(frame, idx, TableEntry::INVALID.raw());
        }
        // SAFETY: `dsb ishst` ensures zeroed descriptor stores are globally visible to the
        // hardware table walker before any parent `TableEntry` links to `frame`.
        unsafe {
            core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
        }
        Ok(frame)
    }
}

/// Per-domain `L0` root table registry (`roots[0]` = `TTBR1_EL1` kernel, `roots[1..]` = `TTBR0_EL1`).
struct DomainTableSet<const MAX_DOMAINS: usize> {
    roots: [Option<FrameAddress>; MAX_DOMAINS],
    asid_mask: u16,
}

impl<const MAX_DOMAINS: usize> DomainTableSet<MAX_DOMAINS> {
    const fn from_parts(roots: [Option<FrameAddress>; MAX_DOMAINS], asid_mask: u16) -> Self {
        Self { roots, asid_mask }
    }

    fn with_kernel_root(kernel_l0: FrameAddress, asid_mask: u16) -> Self {
        let mut roots = [None; MAX_DOMAINS];
        roots[0] = Some(kernel_l0);
        Self::from_parts(roots, asid_mask)
    }

    fn root_of(&self, domain: DomainId) -> Result<Option<FrameAddress>, PlatformFault> {
        let idx = usize::from(domain.raw());
        if idx >= MAX_DOMAINS {
            return Err(PlatformFault::InvalidDomain);
        }
        Ok(self.roots[idx])
    }

    fn assign_root(&mut self, domain: DomainId, l0: FrameAddress) -> Result<(), PlatformFault> {
        let idx = usize::from(domain.raw());
        if idx >= MAX_DOMAINS {
            return Err(PlatformFault::InvalidDomain);
        }
        self.roots[idx] = Some(l0);
        Ok(())
    }

    const fn asid_of(&self, domain: DomainId) -> u16 {
        domain.raw() & self.asid_mask
    }
}

/// Active ARMv8-A 4-level (`L0 -> L1 -> L2 -> L3`, `4 KiB` granule) hardware [`Mmu`].
///
/// Enforces strict `W^X` (`PXN`/`UXN`/`AP` + `SCTLR_EL1.WXN = 1`), hardware `ASID` tagging on
/// `TTBR0_EL1`, `TCR_EL1.EPD0 = 1` lower-half walk disablement while in [`DomainId::KERNEL`],
/// and architectural Break-Before-Make (`BBM`) TLB invalidation on remap/unmap.
pub struct LiveAarch64Mmu<
    P = QuotaFramePool<ContiguousFramePool<4>>,
    const MAX_DOMAINS: usize = MAX_AARCH64_DOMAINS,
> {
    arena: PageTableArena<P>,
    domains: DomainTableSet<MAX_DOMAINS>,
    tcr_user_enabled: u64,
}

impl<P, const MAX_DOMAINS: usize> LiveAarch64Mmu<P, MAX_DOMAINS> {
    /// Returns the number of 4 KiB page-table frames currently allocated across all levels.
    #[must_use]
    pub const fn claimed_table_frames(&self) -> usize {
        self.arena.claimed()
    }
}

impl<P: FramePool, const MAX_DOMAINS: usize> LiveAarch64Mmu<P, MAX_DOMAINS> {
    const fn new(
        arena: PageTableArena<P>,
        domains: DomainTableSet<MAX_DOMAINS>,
        tcr_user_enabled: u64,
    ) -> Self {
        Self {
            arena,
            domains,
            tcr_user_enabled,
        }
    }

    fn ensure_domain_l0(&mut self, domain: DomainId) -> Result<FrameAddress, PlatformFault> {
        if let Some(existing) = self.domains.root_of(domain)? {
            return Ok(existing);
        }
        let fresh_l0 = self.arena.acquire_zeroed_table()?;
        self.domains.assign_root(domain, fresh_l0)?;
        Ok(fresh_l0)
    }

    fn descend_or_create(
        &mut self,
        parent_table: FrameAddress,
        slot: usize,
        realm: TableRealm,
    ) -> Result<FrameAddress, PlatformFault> {
        let current = TableEntry::from_raw(self.arena.read_slot(parent_table, slot));
        if let Some(child) = current.next_table() {
            return Ok(child);
        }
        let child = self.arena.acquire_zeroed_table()?;
        let linked = TableEntry::pointing_to(child, realm);
        self.arena.write_slot(parent_table, slot, linked.raw());
        // SAFETY: `dsb ishst` orders table-entry publication after child zeroing.
        unsafe {
            core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
        }
        Ok(child)
    }

    fn walk_existing_l3(
        &self,
        domain: DomainId,
        walk: TableWalkIndices,
    ) -> Result<Option<FrameAddress>, PlatformFault> {
        let Some(l0) = self.domains.root_of(domain)? else {
            return Ok(None);
        };
        let Some(l1) = TableEntry::from_raw(self.arena.read_slot(l0, walk.slot_at(TableLevel::L0)))
            .next_table()
        else {
            return Ok(None);
        };
        let Some(l2) = TableEntry::from_raw(self.arena.read_slot(l1, walk.slot_at(TableLevel::L1)))
            .next_table()
        else {
            return Ok(None);
        };
        Ok(
            TableEntry::from_raw(self.arena.read_slot(l2, walk.slot_at(TableLevel::L2)))
                .next_table(),
        )
    }

    fn invalidate_page_tlb(&self, domain: DomainId, page: VirtualPage) {
        let vpn44 = (page.raw() >> 12) & TLBI_VA_PAGE_MASK;
        match TableRealm::of_domain(domain) {
            TableRealm::KernelUpper => {
                // SAFETY: `tlbi vaae1is` invalidates Stage-1 `EL1` translations for `vpn44`
                // across all ASIDs within the Inner Shareable domain.
                unsafe {
                    core::arch::asm!(
                        "dsb ishst",
                        "tlbi vaae1is, {0}",
                        "dsb ish",
                        "isb",
                        in(reg) vpn44,
                        options(nostack, preserves_flags),
                    );
                }
            }
            TableRealm::UserLower => {
                let asid = u64::from(self.domains.asid_of(domain));
                let operand = (asid << 48) | vpn44;
                // SAFETY: `tlbi vae1is` invalidates Stage-1 translations matching `(asid, vpn44)`
                // across the Inner Shareable domain without flushing unrelated ASIDs.
                unsafe {
                    core::arch::asm!(
                        "dsb ishst",
                        "tlbi vae1is, {0}",
                        "dsb ish",
                        "isb",
                        in(reg) operand,
                        options(nostack, preserves_flags),
                    );
                }
            }
        }
    }
}

impl<P: FramePool, const MAX_DOMAINS: usize> Mmu for LiveAarch64Mmu<P, MAX_DOMAINS> {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        if domain == DomainId::KERNEL {
            let tcr_kernel_only = self.tcr_user_enabled | TCR_EPD0_DISABLE;
            // SAFETY: Setting `TCR_EL1.EPD0 = 1` and zeroing `TTBR0_EL1` disables lower-half
            // walks while leaving higher-half `TTBR1_EL1` kernel execution untouched.
            unsafe {
                core::arch::asm!(
                    "msr tcr_el1, {0}",
                    "msr ttbr0_el1, xzr",
                    "isb",
                    in(reg) tcr_kernel_only,
                    options(nomem, nostack, preserves_flags),
                );
            }
            return Ok(());
        }

        let l0 = self.ensure_domain_l0(domain)?;
        let asid = u64::from(self.domains.asid_of(domain));
        let ttbr0 = (asid << 48) | l0.raw();
        let tcr_with_user = self.tcr_user_enabled;
        // SAFETY: `l0` is a valid 4 KiB-aligned `L0` page-table frame owned by `domain`;
        // installing `TTBR0_EL1` before clearing `EPD0` prevents transient walks of stale roots.
        unsafe {
            core::arch::asm!(
                "msr ttbr0_el1, {0}",
                "isb",
                "msr tcr_el1, {1}",
                "isb",
                in(reg) ttbr0,
                in(reg) tcr_with_user,
                options(nomem, nostack, preserves_flags),
            );
        }
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        let domain = mapping.domain();
        let page = mapping.page();
        let realm = TableRealm::validate(domain, page)?;

        let leaf = LeafPageEntry::for_mapping(mapping.frame(), mapping.access(), realm);
        assert!(leaf.satisfies_wx(), "VMSAv8-64 W^X invariant violated");

        let walk = TableWalkIndices::from_page(page);
        let l0 = self.ensure_domain_l0(domain)?;
        let l1 = self.descend_or_create(l0, walk.slot_at(TableLevel::L0), realm)?;
        let l2 = self.descend_or_create(l1, walk.slot_at(TableLevel::L1), realm)?;
        let l3 = self.descend_or_create(l2, walk.slot_at(TableLevel::L2), realm)?;

        let l3_slot = walk.slot_at(TableLevel::L3);
        let previous = LeafPageEntry::from_raw(self.arena.read_slot(l3, l3_slot));
        if previous.is_valid() {
            // Architectural ARMv8-A Break-Before-Make (BBM): clear valid entry + shoot down TLB
            // before installing updated permissions or frame address.
            self.arena
                .write_slot(l3, l3_slot, LeafPageEntry::INVALID.raw());
            self.invalidate_page_tlb(domain, page);
        }

        self.arena.write_slot(l3, l3_slot, leaf.raw());
        // SAFETY: `dsb ishst; isb` ensures the newly written `L3` entry is visible to subsequent
        // hardware table walks before returning to the caller.
        unsafe {
            core::arch::asm!("dsb ishst", "isb", options(nostack, preserves_flags));
        }
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        let _realm = TableRealm::validate(domain, page)?;

        let walk = TableWalkIndices::from_page(page);
        let l3 = self
            .walk_existing_l3(domain, walk)?
            .ok_or(PlatformFault::NotMapped)?;
        let l3_slot = walk.slot_at(TableLevel::L3);
        let existing = LeafPageEntry::from_raw(self.arena.read_slot(l3, l3_slot));
        if !existing.is_valid() {
            return Err(PlatformFault::NotMapped);
        }

        self.arena
            .write_slot(l3, l3_slot, LeafPageEntry::INVALID.raw());
        self.invalidate_page_tlb(domain, page);
        Ok(())
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        // SAFETY: `tlbi vmalle1is` with full `dsb ish` + `isb` synchronization invalidates all
        // `EL1`/`EL0` Stage-1 TLB entries across the Inner Shareable domain.
        unsafe {
            core::arch::asm!(
                "dsb ishst",
                "tlbi vmalle1is",
                "dsb ish",
                "isb",
                options(nostack, preserves_flags),
            );
        }
        Ok(())
    }
}

/// Envelope wrapping an [`Mmu`] in [`SafeMmu`] with AArch64's 48-bit canonical split and domain ceiling.
pub struct SafeAarch64Mmu<M> {
    inner: SafeMmu<M>,
}

impl<M> SafeAarch64Mmu<M> {
    const fn from_inner(inner: SafeMmu<M>) -> Self {
        Self { inner }
    }

    /// Secondary constructor wrapping `mmu` with AArch64's domain limit and canonical VA bounds.
    pub const fn new(mmu: M) -> Self {
        Self::from_inner(SafeMmu::new(
            MAX_AARCH64_DOMAINS as u16,
            USER_VA_CEILING,
            KERNEL_VA_FLOOR,
            mmu,
        ))
    }
}

impl<M: Mmu> Mmu for SafeAarch64Mmu<M> {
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

/// Hardware `PAR_EL1` translation verdict produced by an `AT S1E*` instruction.
#[derive(Clone, Copy)]
struct ParOutcome {
    raw: u64,
}

impl ParOutcome {
    const fn new(raw: u64) -> Self {
        Self { raw }
    }

    const fn resolved_frame(self) -> Option<FrameAddress> {
        if (self.raw & PAR_FAULT_BIT) == 0 {
            FrameAddress::from_aligned(self.raw & PAR_PA_MASK)
        } else {
            None
        }
    }
}

/// Live hardware `AT S1E*` Stage-1 address-translation probe reading `PAR_EL1`.
#[derive(Clone, Copy)]
pub struct AddressProbe {
    vaddr: u64,
}

impl AddressProbe {
    /// Code-free constructor binding `vaddr` to probe through the CPU's live MMU.
    pub const fn new(vaddr: u64) -> Self {
        Self { vaddr }
    }

    /// Queries the hardware MMU whether privileged `EL1` may **read** `vaddr` (`AT S1E1R`).
    #[must_use]
    pub fn el1_read(self) -> Option<FrameAddress> {
        let par: u64;
        // SAFETY: `AT S1E1R` performs a side-effect-free hardware MMU lookup into `PAR_EL1`
        // without dereferencing `self.vaddr` or raising a synchronous abort.
        unsafe {
            core::arch::asm!(
                "at s1e1r, {0}",
                "isb",
                "mrs {1}, par_el1",
                in(reg) self.vaddr,
                out(reg) par,
                options(nomem, nostack, preserves_flags),
            );
        }
        ParOutcome::new(par).resolved_frame()
    }

    /// Queries the hardware MMU whether privileged `EL1` may **write** `vaddr` (`AT S1E1W`).
    #[must_use]
    pub fn el1_write(self) -> Option<FrameAddress> {
        let par: u64;
        // SAFETY: `AT S1E1W` performs a side-effect-free hardware MMU write-permission lookup
        // into `PAR_EL1` without mutating memory or raising a synchronous abort.
        unsafe {
            core::arch::asm!(
                "at s1e1w, {0}",
                "isb",
                "mrs {1}, par_el1",
                in(reg) self.vaddr,
                out(reg) par,
                options(nomem, nostack, preserves_flags),
            );
        }
        ParOutcome::new(par).resolved_frame()
    }

    /// Queries the hardware MMU whether unprivileged `EL0` may **read** `vaddr` (`AT S1E0R`).
    #[must_use]
    pub fn el0_read(self) -> Option<FrameAddress> {
        let par: u64;
        // SAFETY: `AT S1E0R` performs a side-effect-free `EL0` read-permission lookup in `PAR_EL1`.
        unsafe {
            core::arch::asm!(
                "at s1e0r, {0}",
                "isb",
                "mrs {1}, par_el1",
                in(reg) self.vaddr,
                out(reg) par,
                options(nomem, nostack, preserves_flags),
            );
        }
        ParOutcome::new(par).resolved_frame()
    }

    /// Queries the hardware MMU whether unprivileged `EL0` may **write** `vaddr` (`AT S1E0W`).
    #[must_use]
    pub fn el0_write(self) -> Option<FrameAddress> {
        let par: u64;
        // SAFETY: `AT S1E0W` performs a side-effect-free `EL0` write-permission lookup in `PAR_EL1`.
        unsafe {
            core::arch::asm!(
                "at s1e0w, {0}",
                "isb",
                "mrs {1}, par_el1",
                in(reg) self.vaddr,
                out(reg) par,
                options(nomem, nostack, preserves_flags),
            );
        }
        ParOutcome::new(par).resolved_frame()
    }
}

/// Bounds-checked 64-bit word slot inside a hardware-verified [`VirtualPage`].
#[derive(Clone, Copy)]
pub struct MappedWordSlot {
    page: VirtualPage,
    word_index: usize,
}

impl MappedWordSlot {
    /// Primary code-free constructor targeting `word_index` (`0..512`) inside `page`.
    pub const fn at_offset(page: VirtualPage, word_index: usize) -> Self {
        Self { page, word_index }
    }

    /// Secondary code-free constructor targeting word offset `0` of `page`.
    pub const fn new(page: VirtualPage) -> Self {
        Self::at_offset(page, 0)
    }

    fn resolved_addr(self) -> u64 {
        assert!(!self.page.is_null(), "refusing to access null page");
        assert!(
            self.word_index < ENTRIES_PER_TABLE,
            "64-bit word offset exceeds 4 KiB VirtualPage bounds"
        );
        self.page.raw() + (self.word_index as u64) * (core::mem::size_of::<u64>() as u64)
    }

    /// Writes `word` after confirming live hardware `EL1` write permission via [`AddressProbe`].
    pub fn store(self, word: u64) {
        let addr = self.resolved_addr();
        assert!(
            AddressProbe::new(addr).el1_write().is_some(),
            "refusing to store to unmapped or read-only virtual page"
        );
        let ptr = addr as *mut u64;
        // SAFETY: `resolved_addr` guarantees 8-byte alignment inside a non-null 4 KiB page,
        // and `AddressProbe::el1_write` confirmed a live writable page in hardware.
        unsafe {
            core::ptr::write_volatile(ptr, word);
        }
    }

    /// Reads the `u64` word after confirming live hardware `EL1` read permission via [`AddressProbe`].
    #[must_use]
    pub fn load(self) -> u64 {
        let addr = self.resolved_addr();
        assert!(
            AddressProbe::new(addr).el1_read().is_some(),
            "refusing to load from unmapped virtual page"
        );
        let ptr = addr as *const u64;
        // SAFETY: `resolved_addr` guarantees 8-byte alignment inside a non-null 4 KiB page,
        // and `AddressProbe::el1_read` confirmed a live readable page in the active translation tables.
        unsafe { core::ptr::read_volatile(ptr) }
    }
}

/// Encapsulated higher-half linker image verifying live `TTBR1_EL1` `W^X` and stack-guard rules.
///
/// Exposes zero raw address getters (*Tell, Don't Ask*).
#[derive(Clone, Copy)]
pub struct KernelImageLayout {
    rx_base: u64,
    ro_base: u64,
    rw_base: u64,
    guard_base: u64,
}

impl KernelImageLayout {
    /// Primary code-free constructor binding higher-half section bases.
    pub const fn new(rx_base: u64, ro_base: u64, rw_base: u64, guard_base: u64) -> Self {
        Self {
            rx_base,
            ro_base,
            rw_base,
            guard_base,
        }
    }

    /// Secondary constructor reading the active ELF image's linker-exported section bases.
    #[must_use]
    pub fn current() -> Self {
        Self::new(
            core::ptr::addr_of!(__rx_start) as u64,
            core::ptr::addr_of!(__ro_start) as u64,
            core::ptr::addr_of!(__rw_arena_start) as u64,
            core::ptr::addr_of!(__stack_guard_start) as u64,
        )
    }

    /// Asserts via hardware `AT` probes that `.text` (`R-X`), `.rodata` (`R--`), `.stack` (`RW-`),
    /// the unmapped 4 KiB stack guard page, and `EPD0 = 1` tear-down at `bootstrap_base` hold.
    pub fn verify_protection(self, bootstrap_base: u64) {
        let rx = AddressProbe::new(self.rx_base);
        assert!(rx.el1_read().is_some(), "kernel .text must be EL1-readable");
        assert!(
            rx.el1_write().is_none(),
            "kernel .text must be non-writable (W^X)"
        );
        assert!(
            rx.el0_read().is_none(),
            "kernel .text must be inaccessible to EL0"
        );

        let ro = AddressProbe::new(self.ro_base);
        assert!(
            ro.el1_read().is_some(),
            "kernel .rodata must be EL1-readable"
        );
        assert!(
            ro.el1_write().is_none(),
            "kernel .rodata must be non-writable"
        );
        assert!(
            ro.el0_read().is_none(),
            "kernel .rodata must be inaccessible to EL0"
        );

        let rw = AddressProbe::new(self.rw_base);
        assert!(
            rw.el1_read().is_some(),
            "kernel stack/arena must be readable"
        );
        assert!(
            rw.el1_write().is_some(),
            "kernel stack/arena must be writable"
        );
        assert!(
            rw.el0_read().is_none(),
            "kernel stack/arena must be inaccessible to EL0"
        );

        let guard = AddressProbe::new(self.guard_base);
        assert!(
            guard.el1_read().is_none() && guard.el1_write().is_none(),
            "4 KiB kernel stack guard page must remain unmapped"
        );

        assert!(
            AddressProbe::new(bootstrap_base).el1_read().is_none(),
            "early physical bootstrap mapping must be torn down via EPD0=1"
        );
    }
}

/// Unmapped physical RAM window starting immediately after the kernel image (`__free_ram_phys_start`).
#[derive(Clone, Copy)]
pub struct FreeRamWindow {
    frame_count: usize,
}

impl FreeRamWindow {
    /// Code-free constructor requesting `frame_count` 4 KiB frames above `__free_ram_phys_start`.
    pub const fn new(frame_count: usize) -> Self {
        Self { frame_count }
    }

    /// Resolves the physical [`FrameSpan`] for isolated `TTBR0_EL1` domain allocation.
    #[must_use]
    pub fn span(self) -> FrameSpan {
        let virt_start = core::ptr::addr_of!(__free_ram_virt_start) as u64;
        let phys_start = virt_start - KERNEL_VA_OFFSET;
        let base = FrameAddress::from_aligned(phys_start)
            .expect("__free_ram_virt_start must be 4 KiB-aligned");
        FrameSpan::new(base, self.frame_count)
    }
}

/// Contiguous 4 KiB-aligned higher-half kernel segment mapped with uniform [`PageAccess`].
#[derive(Clone, Copy)]
struct KernelSegment {
    vstart: usize,
    vend: usize,
    access: PageAccess,
}

impl KernelSegment {
    const fn new(vstart: usize, vend: usize, access: PageAccess) -> Self {
        Self {
            vstart,
            vend,
            access,
        }
    }

    fn map_into<M: Mmu>(self, mmu: &mut M) -> usize {
        assert!(
            self.vstart.is_multiple_of(PAGE_BYTES)
                && self.vend.is_multiple_of(PAGE_BYTES)
                && self.vend >= self.vstart,
            "linker kernel segment bounds must be 4 KiB-aligned"
        );
        let mut cursor = self.vstart;
        let mut count = 0;
        while cursor < self.vend {
            let vaddr = cursor as u64;
            let paddr = vaddr - KERNEL_VA_OFFSET;
            let page = VirtualPage::from_aligned(vaddr).expect("4 KiB-aligned kernel VMA");
            let frame = FrameAddress::from_aligned(paddr).expect("4 KiB-aligned kernel LMA");
            mmu.map(PageMapping::new(DomainId::KERNEL, page, frame, self.access))
                .expect("failed to populate TTBR1_EL1 4-level kernel page table");
            cursor += PAGE_BYTES;
            count += 1;
        }
        count
    }
}

/// Decoded `ID_AA64MMFR0_EL1` translation control profile (`IPS` + `ASID` width).
#[derive(Clone, Copy)]
struct MmuFeatureId {
    mmfr0: u64,
}

impl MmuFeatureId {
    const fn from_raw(mmfr0: u64) -> Self {
        Self { mmfr0 }
    }

    fn current() -> Self {
        let mmfr0: u64;
        // SAFETY: `ID_AA64MMFR0_EL1` is a read-only `EL1` feature identification register.
        unsafe {
            core::arch::asm!(
                "mrs {}, id_aa64mmfr0_el1",
                out(reg) mmfr0,
                options(nomem, nostack, preserves_flags),
            );
        }
        Self::from_raw(mmfr0)
    }

    const fn has_16bit_asid(self) -> bool {
        ((self.mmfr0 >> 4) & 0xf) == 0b0010
    }

    const fn asid_mask(self) -> u16 {
        if self.has_16bit_asid() {
            u16::MAX
        } else {
            0x00ff
        }
    }

    const fn asid_bits(self) -> u8 {
        if self.has_16bit_asid() {
            16
        } else {
            8
        }
    }

    const fn tcr_user_enabled(self) -> u64 {
        let raw_pa = self.mmfr0 & 0x7;
        let pa_range = if raw_pa > 5 { 5 } else { raw_pa };
        let as_flag = if self.has_16bit_asid() {
            TCR_ASID_16BIT
        } else {
            0
        };
        TCR_BASE_4K_48BIT | (pa_range << 32) | as_flag
    }
}

/// Bootstrap contract transitioning early boot tables into a 4-level `W^X` [`LiveAarch64Mmu`].
pub trait MmuBlueprint {
    /// Builds 4-level `TTBR1_EL1` tables, activates `SCTLR_EL1.WXN`, and returns [`LiveAarch64Mmu`].
    fn initialize(self, console: &mut dyn Console) -> LiveAarch64Mmu;
}

/// Uninitialized ARMv8-A 4-level MMU blueprint holding core `EL1` peripheral apertures to map.
#[derive(Clone, Copy)]
pub struct UnarmedMmu {
    uart: MmioRegion,
    gicd: MmioRegion,
    gicc: MmioRegion,
}

impl UnarmedMmu {
    /// Code-free constructor binding `uart`, `gicd`, and `gicc` higher-half apertures.
    pub const fn new(uart: MmioRegion, gicd: MmioRegion, gicc: MmioRegion) -> Self {
        Self { uart, gicd, gicc }
    }
}

/// [`MmuBlueprint`] decorator mapping an additional higher-half [`MmioRegion`] into `TTBR1_EL1`
/// immediately after `origin` activates the 4-level `W^X` kernel page tables.
pub struct MappedApertureMmu<M> {
    aperture: MmioRegion,
    origin: M,
}

impl<M> MappedApertureMmu<M> {
    /// Code-free primary constructor wrapping `origin` with an extra kernel MMIO `aperture`.
    pub const fn new(aperture: MmioRegion, origin: M) -> Self {
        Self { aperture, origin }
    }
}

impl<M: MmuBlueprint> MmuBlueprint for MappedApertureMmu<M> {
    fn initialize(self, console: &mut dyn Console) -> LiveAarch64Mmu {
        let mut live = self.origin.initialize(console);
        self.aperture
            .map_into_kernel(&mut live, KERNEL_VA_OFFSET)
            .expect("failed to map additional kernel MMIO aperture into TTBR1_EL1");
        live
    }
}

impl MmuBlueprint for UnarmedMmu {
    fn initialize(self, console: &mut dyn Console) -> LiveAarch64Mmu {
        let pt_vstart = core::ptr::addr_of!(__pt_arena_start) as usize;
        let pt_vend = core::ptr::addr_of!(__pt_arena_end) as usize;
        let pt_frames = (pt_vend - pt_vstart) / PAGE_BYTES;
        let pt_phys_base = FrameAddress::from_aligned((pt_vstart as u64) - KERNEL_VA_OFFSET)
            .expect("__pt_arena_start must be 4 KiB-aligned");
        let pt_span = FrameSpan::new(pt_phys_base, pt_frames);

        let mut arena = PageTableArena::new(
            pt_span,
            KERNEL_VA_OFFSET,
            QuotaFramePool::new(pt_frames, ContiguousFramePool::<4>::new(pt_span)),
        );
        let kernel_l0 = arena
            .acquire_zeroed_table()
            .expect("failed to allocate TTBR1_EL1 L0 root frame");

        let features = MmuFeatureId::current();
        let tcr_user_enabled = features.tcr_user_enabled();
        let asid_bits = features.asid_bits();
        let domains = DomainTableSet::with_kernel_root(kernel_l0, features.asid_mask());
        let mut live = LiveAarch64Mmu::new(arena, domains, tcr_user_enabled);

        let rx_pages = KernelSegment::new(
            core::ptr::addr_of!(__rx_start) as usize,
            core::ptr::addr_of!(__rx_end) as usize,
            PageAccess::ReadExecute,
        )
        .map_into(&mut live);
        let ro_pages = KernelSegment::new(
            core::ptr::addr_of!(__ro_start) as usize,
            core::ptr::addr_of!(__ro_end) as usize,
            PageAccess::ReadOnly,
        )
        .map_into(&mut live);
        let rw_data_pages = KernelSegment::new(
            core::ptr::addr_of!(__rw_data_start) as usize,
            core::ptr::addr_of!(__rw_data_end) as usize,
            PageAccess::ReadWrite,
        )
        .map_into(&mut live);
        // Deliberately leave `[__stack_guard_start, __stack_guard_end)` unmapped in `L3`!
        let guard_bytes = (core::ptr::addr_of!(__stack_guard_end) as usize)
            - (core::ptr::addr_of!(__stack_guard_start) as usize);
        assert_eq!(guard_bytes, PAGE_BYTES, "stack guard must span 4 KiB");

        let rw_arena_pages = KernelSegment::new(
            core::ptr::addr_of!(__rw_arena_start) as usize,
            core::ptr::addr_of!(__rw_arena_end) as usize,
            PageAccess::ReadWrite,
        )
        .map_into(&mut live);

        self.uart
            .map_into_kernel(&mut live, KERNEL_VA_OFFSET)
            .expect("failed to map PL011 UART MMIO into TTBR1_EL1");
        self.gicd
            .map_into_kernel(&mut live, KERNEL_VA_OFFSET)
            .expect("failed to map GICD MMIO into TTBR1_EL1");
        self.gicc
            .map_into_kernel(&mut live, KERNEL_VA_OFFSET)
            .expect("failed to map GICC MMIO into TTBR1_EL1");

        let tcr_kernel_only = tcr_user_enabled | TCR_EPD0_DISABLE;
        let ttbr1_root = kernel_l0.raw();
        // SAFETY: `kernel_l0` maps all active higher-half `.text` (`R-X`), `.rodata` (`R--`),
        // `.data`/`.bss`/`.stack`/`.pt_arena` (`RW-`), and peripheral MMIO apertures at the exact
        // virtual addresses currently in use. Switching `TTBR1_EL1`, disabling `EPD0`, flushing
        // all `EL1` TLBs, and enabling `SCTLR_EL1.WXN` transitions seamlessly into strict `W^X`.
        unsafe {
            core::arch::asm!(
                "dsb ishst",
                "msr mair_el1, {mair}",
                "msr tcr_el1, {tcr}",
                "msr ttbr1_el1, {ttbr1}",
                "msr ttbr0_el1, xzr",
                "isb",
                "tlbi vmalle1is",
                "dsb ish",
                "isb",
                "mrs {tmp}, sctlr_el1",
                "orr {tmp}, {tmp}, {wxn}",
                "msr sctlr_el1, {tmp}",
                "isb",
                mair = in(reg) MAIR_ATTR_VALUE,
                tcr = in(reg) tcr_kernel_only,
                ttbr1 = in(reg) ttbr1_root,
                tmp = out(reg) _,
                wxn = in(reg) SCTLR_WXN_ENABLE,
                options(nostack, preserves_flags),
            );
        }

        Scribe::new(TaggedConsole::new(console, "[MMU  ] ")).inscribe_line(format_args!(
            "4-level VMSAv8-64 active (TTBR1={ttbr1_root:#010x}, R-X={rx_pages}p R--={ro_pages}p RW-={}p, WXN=1, ASID={asid_bits}-bit, PT={}f)",
            rw_data_pages + rw_arena_pages,
            live.claimed_table_frames()
        ));

        live
    }
}
