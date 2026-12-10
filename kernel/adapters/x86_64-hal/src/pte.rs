//! x86_64 4-level long-mode paging value objects (`PML4 -> PDPT -> PD -> PT`),
//! strict `W^X` PTE encoding (via NX bit 63), and 12-bit PCID `CR3` descriptors.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{FrameAddress, PageAccess, VirtualPage};

/// Number of 64-bit entries per 4 KiB x86_64 page table.
pub const ENTRIES_PER_TABLE: usize = 512;
/// Architectural 4 KiB page size in bytes.
pub const PAGE_BYTES: u64 = 4096;
/// Exclusive upper bound of lower-half canonical user-space virtual addresses (`0x0000_8000_0000_0000`).
pub const X86_USER_VA_LIMIT: u64 = 0x0000_8000_0000_0000;
/// Higher-half canonical kernel direct-map offset (`0xFFFF_8000_0000_0000`).
pub const KERNEL_HIGHER_HALF_OFFSET: u64 = 0xFFFF_8000_0000_0000;
/// Maximum architectural 12-bit PCID value (`0..=4095`).
pub const MAX_PCID: u16 = 0x0FFF;

/// PTE bit 0: Present.
pub const PTE_PRESENT: u64 = 1 << 0;
/// PTE bit 1: Writable.
pub const PTE_WRITABLE: u64 = 1 << 1;
/// PTE bit 2: User-accessible (`CPL=3`).
pub const PTE_USER: u64 = 1 << 2;
/// PTE bit 3: Page-level Write-Through (`PWT`).
pub const PTE_PWT: u64 = 1 << 3;
/// PTE bit 4: Page-level Cache Disable (`PCD`, used for uncachable MMIO).
pub const PTE_PCD: u64 = 1 << 4;
/// PTE bit 5: Accessed.
pub const PTE_ACCESSED: u64 = 1 << 5;
/// PTE bit 6: Dirty.
pub const PTE_DIRTY: u64 = 1 << 6;
/// PTE bit 8: Global (retained across CR3 reloads when `CR4.PGE = 1`).
pub const PTE_GLOBAL: u64 = 1 << 8;
/// PTE bit 63: No-Execute (`NX` / `XD`, requires `EFER.NXE = 1`).
pub const PTE_NO_EXECUTE: u64 = 1 << 63;

/// CR3 bit 63: Do not invalidate PCID TLB entries on `mov cr3` (requires `CR4.PCIDE = 1`).
pub const CR3_NO_FLUSH: u64 = 1 << 63;

/// Physical address mask inside an x86_64 4-level PTE (bits 12..51).
const PTE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Typed x86_64 privilege ring replacing raw boolean `user_accessible` flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivilegeRing {
    /// Supervisor Ring 0 (`U/S = 0`).
    KernelRing0,
    /// Unprivileged User Ring 3 (`U/S = 1`).
    UserRing3,
}

impl PrivilegeRing {
    const fn pte_flag(self) -> u64 {
        match self {
            Self::KernelRing0 => 0,
            Self::UserRing3 => PTE_USER,
        }
    }
}

/// Typed `CR3` TLB invalidation action replacing raw boolean `no_flush` flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cr3TlbAction {
    /// Flush non-global TLB entries for this PCID on `CR3` load (bit 63 = 0).
    FlushOnLoad,
    /// Preserve cached TLB entries tagged with this PCID (bit 63 = 1, requires `CR4.PCIDE`).
    PreservePcid,
}

/// Immutable validated 48-bit canonical x86_64 virtual address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct X86Va(u64);

impl X86Va {
    /// Constructs a canonical 48-bit [`X86Va`], returning `None` for non-canonical addresses.
    #[must_use]
    pub const fn canonical(raw: u64) -> Option<Self> {
        let sign_bit = (raw >> 47) & 1;
        let upper = raw >> 48;
        let expected = if sign_bit == 1 { 0xFFFF } else { 0x0000 };
        if upper == expected {
            Some(Self(raw))
        } else {
            None
        }
    }

    /// Constructs a validated user-space [`X86Va`] from a [`VirtualPage`] (non-null, lower-half).
    #[must_use]
    pub const fn from_user_page(page: VirtualPage) -> Option<Self> {
        let raw = page.raw();
        if raw == 0 || raw >= X86_USER_VA_LIMIT {
            return None;
        }
        Self::canonical(raw)
    }

    /// Returns the raw 64-bit virtual address.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` when this address resides in the lower canonical user half.
    #[must_use]
    pub const fn is_user(self) -> bool {
        self.0 < X86_USER_VA_LIMIT
    }

    /// 9-bit PML4 index (bits 39..47).
    #[must_use]
    pub const fn pml4_index(self) -> usize {
        ((self.0 >> 39) & 0x1FF) as usize
    }

    /// 9-bit PDPT index (bits 30..38).
    #[must_use]
    pub const fn pdpt_index(self) -> usize {
        ((self.0 >> 30) & 0x1FF) as usize
    }

    /// 9-bit PD index (bits 21..29).
    #[must_use]
    pub const fn pd_index(self) -> usize {
        ((self.0 >> 21) & 0x1FF) as usize
    }

    /// 9-bit PT index (bits 12..20).
    #[must_use]
    pub const fn pt_index(self) -> usize {
        ((self.0 >> 12) & 0x1FF) as usize
    }
}

/// Immutable x86_64 4-level page-table entry enforcing strict `W^X` invariants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct X86Pte(u64);

impl X86Pte {
    /// Empty non-present entry (`0`).
    pub const INVALID: Self = Self(0);

    /// Constructs a raw PTE, rejecting any present entry that is both Writable and Executable.
    #[must_use]
    pub const fn from_raw_checked(raw: u64) -> Option<Self> {
        let present = (raw & PTE_PRESENT) != 0;
        let writable = (raw & PTE_WRITABLE) != 0;
        let executable = (raw & PTE_NO_EXECUTE) == 0;
        if present && writable && executable {
            return None;
        }
        Some(Self(raw))
    }

    /// Builds an intermediate branch PTE pointing to a child page table at `table_phys`.
    #[must_use]
    pub const fn branch(table_phys: FrameAddress, ring: PrivilegeRing) -> Self {
        Self((table_phys.raw() & PTE_ADDR_MASK) | PTE_PRESENT | PTE_WRITABLE | ring.pte_flag())
    }

    /// Builds a leaf 4 KiB PTE for `frame` and `access` with strict `W^X` (`NX` set on all writable pages).
    #[must_use]
    pub const fn leaf(frame: FrameAddress, access: PageAccess, ring: PrivilegeRing) -> Self {
        let flags = match access {
            PageAccess::ReadOnly => PTE_PRESENT | PTE_NO_EXECUTE,
            PageAccess::ReadWrite => PTE_PRESENT | PTE_WRITABLE | PTE_NO_EXECUTE,
            PageAccess::ReadExecute => PTE_PRESENT,
            PageAccess::DeviceMmio => {
                PTE_PRESENT | PTE_WRITABLE | PTE_PWT | PTE_PCD | PTE_NO_EXECUTE
            }
        };
        Self((frame.raw() & PTE_ADDR_MASK) | flags | ring.pte_flag())
    }

    /// Returns the raw 64-bit hardware descriptor.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` when bit 0 (`PRESENT`) is set.
    #[must_use]
    pub const fn is_present(self) -> bool {
        (self.0 & PTE_PRESENT) != 0
    }

    /// Returns `true` when bit 1 (`WRITABLE`) is set.
    #[must_use]
    pub const fn is_writable(self) -> bool {
        (self.0 & PTE_WRITABLE) != 0
    }

    /// Returns `true` when bit 63 (`NO_EXECUTE`) is clear on a present entry.
    #[must_use]
    pub const fn is_executable(self) -> bool {
        self.is_present() && (self.0 & PTE_NO_EXECUTE) == 0
    }

    /// Returns `true` when bit 2 (`USER`) is set.
    #[must_use]
    pub const fn is_user(self) -> bool {
        (self.0 & PTE_USER) != 0
    }

    /// Extracts the 4 KiB-aligned target physical [`FrameAddress`] when present.
    #[must_use]
    pub const fn frame(self) -> Option<FrameAddress> {
        if !self.is_present() {
            return None;
        }
        FrameAddress::from_aligned(self.0 & PTE_ADDR_MASK)
    }
}

/// Immutable `CR3` register value encoding PML4 physical base, 12-bit PCID, and [`Cr3TlbAction`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cr3Value(u64);

impl Cr3Value {
    /// Builds a `CR3` value for `pml4_phys`, 12-bit `pcid` (`0..=4095`), and `action`.
    #[must_use]
    pub const fn new(pml4_phys: FrameAddress, pcid: u16, action: Cr3TlbAction) -> Option<Self> {
        if pcid > MAX_PCID {
            return None;
        }
        let flush_bit = match action {
            Cr3TlbAction::FlushOnLoad => 0,
            Cr3TlbAction::PreservePcid => CR3_NO_FLUSH,
        };
        Some(Self(
            (pml4_phys.raw() & PTE_ADDR_MASK) | (pcid as u64) | flush_bit,
        ))
    }

    /// Raw 64-bit value written into `CR3`.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Extracted 4 KiB-aligned PML4 physical address.
    #[must_use]
    pub const fn pml4_phys(self) -> u64 {
        self.0 & PTE_ADDR_MASK
    }

    /// Extracted 12-bit PCID tag.
    #[must_use]
    pub const fn pcid(self) -> u16 {
        (self.0 & 0x0FFF) as u16
    }

    /// Returns `true` when bit 63 (`CR3_NO_FLUSH`) is set.
    #[must_use]
    pub const fn preserves_tlb(self) -> bool {
        (self.0 & CR3_NO_FLUSH) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x86_va_validates_48bit_canonical_addresses_and_extracts_indices() {
        assert!(X86Va::canonical(0x0000_7FFF_FFFF_F000).is_some());
        assert!(X86Va::canonical(0xFFFF_8000_0000_0000).is_some());
        assert!(X86Va::canonical(0x0000_8000_0000_0000).is_none());
        assert!(X86Va::canonical(0x1234_0000_0000_0000).is_none());

        let va = X86Va::canonical(0x0000_0080_4020_1000).unwrap();
        assert!(va.is_user());
        assert_eq!(va.pml4_index(), 1);
        assert_eq!(va.pdpt_index(), 1);
        assert_eq!(va.pd_index(), 1);
        assert_eq!(va.pt_index(), 1);
    }

    #[test]
    fn x86_pte_enforces_strict_wx_for_all_page_access_modes() {
        let frame = FrameAddress::from_aligned(0x0020_0000).unwrap();
        let rw = X86Pte::leaf(frame, PageAccess::ReadWrite, PrivilegeRing::UserRing3);
        assert!(rw.is_present() && rw.is_writable() && !rw.is_executable() && rw.is_user());
        assert_eq!(rw.frame(), Some(frame));

        let rx = X86Pte::leaf(frame, PageAccess::ReadExecute, PrivilegeRing::UserRing3);
        assert!(rx.is_present() && !rx.is_writable() && rx.is_executable());

        let mmio = X86Pte::leaf(frame, PageAccess::DeviceMmio, PrivilegeRing::UserRing3);
        assert!(mmio.is_writable() && !mmio.is_executable());
        assert_ne!(mmio.raw() & PTE_PCD, 0);

        let illegal_rwx = PTE_PRESENT | PTE_WRITABLE | frame.raw();
        assert!(X86Pte::from_raw_checked(illegal_rwx).is_none());
    }

    #[test]
    fn cr3_value_packs_pml4_and_12bit_pcid() {
        let pml4 = FrameAddress::from_aligned(0x0040_0000).unwrap();
        let cr3 = Cr3Value::new(pml4, 7, Cr3TlbAction::PreservePcid).unwrap();
        assert_eq!(cr3.pml4_phys(), 0x0040_0000);
        assert_eq!(cr3.pcid(), 7);
        assert!(cr3.preserves_tlb());
        assert!(Cr3Value::new(pml4, 4096, Cr3TlbAction::FlushOnLoad).is_none());
    }
}
