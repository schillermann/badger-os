//! RISC-V **Sv39** 3-level page-table entry (`Sv39Pte`), canonical virtual address (`Sv39Va`),
//! and `satp` register value objects enforcing strict `W^X` at construction.
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{DomainId, FrameAddress, PageAccess, VirtualPage};

/// 4 KiB base page size in bytes.
pub const PAGE_BYTES: u64 = 4096;
/// Number of 64-bit entries per 4 KiB Sv39 page table.
pub const ENTRIES_PER_TABLE: usize = 512;
/// Sv39 higher-half kernel direct-map offset (`-256 GiB`, L2 index 256).
pub const KERNEL_HIGHER_HALF_OFFSET: u64 = 0xffff_ffc0_0000_0000;
/// Exclusive upper bound of canonical Sv39 lower-half user virtual addresses (`256 GiB`).
pub const SV39_USER_VA_LIMIT: u64 = 0x0000_0040_0000_0000;

/// Sv39 PTE flag bits (RISC-V Privileged Architecture Specification §4.4).
pub const PTE_V: u64 = 1 << 0;
pub const PTE_R: u64 = 1 << 1;
pub const PTE_W: u64 = 1 << 2;
pub const PTE_X: u64 = 1 << 3;
pub const PTE_U: u64 = 1 << 4;
pub const PTE_G: u64 = 1 << 5;
pub const PTE_A: u64 = 1 << 6;
pub const PTE_D: u64 = 1 << 7;

/// `satp.MODE` encoding for 39-bit 3-level paging (Sv39).
pub const SATP_MODE_SV39: u64 = 8;

/// Immutable RISC-V Sv39 Page Table Entry enforcing `W^X` and RISC-V reserved-bit legality.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Sv39Pte(u64);

impl Sv39Pte {
    /// Invalid / unmapped empty entry (`0`).
    pub const EMPTY: Self = Self(0);

    /// Wraps a raw 64-bit PTE word (rejecting reserved `W && !R` or `W && X` leaf violations).
    #[must_use]
    pub const fn from_raw_checked(raw: u64) -> Option<Self> {
        if (raw & PTE_V) == 0 {
            return Some(Self(raw));
        }
        let r = (raw & PTE_R) != 0;
        let w = (raw & PTE_W) != 0;
        let x = (raw & PTE_X) != 0;
        // RISC-V Privileged Spec §4.4.1: W=1 with R=0 is reserved; Badger OS forbids W && X.
        if (w && !r) || (w && x) {
            return None;
        }
        Some(Self(raw))
    }

    /// Constructs a non-leaf branch PTE pointing to the next-level page-table physical `frame`.
    #[must_use]
    pub const fn branch(frame: FrameAddress) -> Self {
        let ppn = frame.raw() >> 12;
        Self((ppn << 10) | PTE_V)
    }

    /// Constructs a strict `W^X` user-space 4 KiB leaf PTE for `frame` and `access`.
    ///
    /// Sets `A` (and `D` for writable leaves) eagerly so hardware lacking Svadu never traps on
    /// software-managed dirty/accessed updates.
    #[must_use]
    pub const fn user_leaf(frame: FrameAddress, access: PageAccess) -> Self {
        let ppn = frame.raw() >> 12;
        let flags = match access {
            PageAccess::ReadOnly => PTE_V | PTE_R | PTE_U | PTE_A,
            PageAccess::ReadWrite | PageAccess::DeviceMmio => {
                PTE_V | PTE_R | PTE_W | PTE_U | PTE_A | PTE_D
            }
            PageAccess::ReadExecute => PTE_V | PTE_R | PTE_X | PTE_U | PTE_A,
        };
        Self((ppn << 10) | flags)
    }

    /// Constructs a strict `W^X` supervisor (S-mode) 4 KiB leaf PTE (`U = 0`, `G = 1`).
    #[must_use]
    pub const fn kernel_leaf(frame: FrameAddress, access: PageAccess) -> Self {
        let ppn = frame.raw() >> 12;
        let flags = match access {
            PageAccess::ReadOnly => PTE_V | PTE_R | PTE_G | PTE_A,
            PageAccess::ReadWrite | PageAccess::DeviceMmio => {
                PTE_V | PTE_R | PTE_W | PTE_G | PTE_A | PTE_D
            }
            PageAccess::ReadExecute => PTE_V | PTE_R | PTE_X | PTE_G | PTE_A,
        };
        Self((ppn << 10) | flags)
    }

    /// Constructs a 1 GiB supervisor megapage leaf PTE installed directly in an Sv39 L2 root table.
    ///
    /// Returns `None` if `phys_1gib_base` is not 1 GiB aligned (`0x4000_0000`).
    #[must_use]
    pub const fn kernel_megapage(phys_1gib_base: u64, access: PageAccess) -> Option<Self> {
        const ONE_GIB: u64 = 0x4000_0000;
        if !phys_1gib_base.is_multiple_of(ONE_GIB) {
            return None;
        }
        let ppn = phys_1gib_base >> 12;
        let flags = match access {
            PageAccess::ReadOnly => PTE_V | PTE_R | PTE_G | PTE_A,
            PageAccess::ReadWrite | PageAccess::DeviceMmio => {
                PTE_V | PTE_R | PTE_W | PTE_G | PTE_A | PTE_D
            }
            PageAccess::ReadExecute => PTE_V | PTE_R | PTE_X | PTE_G | PTE_A,
        };
        Some(Self((ppn << 10) | flags))
    }

    /// Returns the raw 64-bit hardware descriptor.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` if `PTE.V == 1`.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        (self.0 & PTE_V) != 0
    }

    /// Returns `true` if this entry is a valid non-leaf pointer (`V=1, R=0, W=0, X=0`).
    #[must_use]
    pub const fn is_branch(self) -> bool {
        self.is_valid() && (self.0 & (PTE_R | PTE_W | PTE_X)) == 0
    }

    /// Returns `true` if this entry is a valid leaf (`V=1` and at least one of `R/W/X` set).
    #[must_use]
    pub const fn is_leaf(self) -> bool {
        self.is_valid() && (self.0 & (PTE_R | PTE_W | PTE_X)) != 0
    }

    /// Returns `true` if both `W` and `X` are set (always `false` for valid Badger OS PTEs).
    #[must_use]
    pub const fn violates_wx(self) -> bool {
        (self.0 & PTE_W) != 0 && (self.0 & PTE_X) != 0
    }

    /// Extracts the 4 KiB-aligned target physical [`FrameAddress`] encoded in `PPN[2:0]`.
    #[must_use]
    pub const fn frame(self) -> Option<FrameAddress> {
        if !self.is_valid() {
            return None;
        }
        let ppn = (self.0 >> 10) & ((1_u64 << 44) - 1);
        FrameAddress::from_aligned(ppn << 12)
    }
}

/// Decomposed canonical Sv39 virtual address (`VPN[2]`, `VPN[1]`, `VPN[0]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sv39Va {
    raw: u64,
}

impl Sv39Va {
    /// Validates that `page` is a canonical Sv39 lower-half user address (`< 256 GiB`) and non-null.
    #[must_use]
    pub const fn user_page(page: VirtualPage) -> Option<Self> {
        let raw = page.raw();
        if raw == 0 || raw >= SV39_USER_VA_LIMIT {
            return None;
        }
        Some(Self { raw })
    }

    /// Validates that `raw` is a canonical Sv39 virtual address (bit 38 sign-extended to 63..39).
    #[must_use]
    pub const fn canonical(raw: u64) -> Option<Self> {
        let sign_bit = (raw >> 38) & 1;
        let upper = raw >> 39;
        let expected_upper = if sign_bit == 1 { 0x1ff_ffff } else { 0 };
        if upper == expected_upper {
            Some(Self { raw })
        } else {
            None
        }
    }

    /// Root L2 table index (`VA[38:30]`, `0..512`).
    #[must_use]
    pub const fn vpn2(self) -> usize {
        ((self.raw >> 30) & 0x1ff) as usize
    }

    /// Middle L1 table index (`VA[29:21]`, `0..512`).
    #[must_use]
    pub const fn vpn1(self) -> usize {
        ((self.raw >> 21) & 0x1ff) as usize
    }

    /// Leaf L0 table index (`VA[20:12]`, `0..512`).
    #[must_use]
    pub const fn vpn0(self) -> usize {
        ((self.raw >> 12) & 0x1ff) as usize
    }

    /// Returns the raw virtual address.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.raw
    }
}

/// Immutable RISC-V `satp` CSR value encoding `MODE=Sv39`, `ASID`, and root L2 `PPN`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct SatpValue(u64);

impl SatpValue {
    /// Encodes `MODE=8 (Sv39)`, `asid`, and 4 KiB-aligned `root_table` physical frame.
    #[must_use]
    pub const fn sv39(domain: DomainId, root_table: FrameAddress) -> Self {
        let asid = domain.raw() as u64;
        let ppn = (root_table.raw() >> 12) & ((1_u64 << 44) - 1);
        Self((SATP_MODE_SV39 << 60) | (asid << 44) | ppn)
    }

    /// Bare (MMU disabled) `satp` value (`0`).
    pub const BARE: Self = Self(0);

    /// Returns the raw 64-bit `satp` CSR word.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Extracts the `MODE` field (`bits [63:60]`).
    #[must_use]
    pub const fn mode(self) -> u64 {
        self.0 >> 60
    }

    /// Extracts the 16-bit `ASID` field (`bits [59:44]`).
    #[must_use]
    pub const fn asid(self) -> u16 {
        ((self.0 >> 44) & 0xffff) as u16
    }

    /// Extracts the root page-table physical [`FrameAddress`].
    #[must_use]
    pub const fn root_frame(self) -> Option<FrameAddress> {
        let ppn = self.0 & ((1_u64 << 44) - 1);
        FrameAddress::from_aligned(ppn << 12)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sv39_pte_enforces_wx_and_rejects_reserved_write_without_read() {
        let frame = FrameAddress::from_aligned(0x8030_0000).unwrap();

        let ro = Sv39Pte::user_leaf(frame, PageAccess::ReadOnly);
        let rw = Sv39Pte::user_leaf(frame, PageAccess::ReadWrite);
        let rx = Sv39Pte::user_leaf(frame, PageAccess::ReadExecute);

        assert!(ro.is_leaf() && !ro.violates_wx());
        assert!(rw.is_leaf() && !rw.violates_wx());
        assert!(rx.is_leaf() && !rx.violates_wx());
        assert_eq!(ro.frame(), Some(frame));
        assert_eq!(rw.raw() & PTE_X, 0);
        assert_eq!(rx.raw() & PTE_W, 0);

        // Reserved W=1, R=0 rejected
        assert!(Sv39Pte::from_raw_checked(PTE_V | PTE_W).is_none());
        // W^X violation W=1, X=1 rejected
        assert!(Sv39Pte::from_raw_checked(PTE_V | PTE_R | PTE_W | PTE_X).is_none());
    }

    #[test]
    fn sv39_va_validates_canonical_bounds_and_extracts_indices() {
        assert!(Sv39Va::user_page(VirtualPage::from_aligned(0).unwrap()).is_none());
        assert!(
            Sv39Va::user_page(VirtualPage::from_aligned(SV39_USER_VA_LIMIT).unwrap()).is_none()
        );

        let va = Sv39Va::user_page(VirtualPage::from_aligned(0x0000_0000_0040_2000).unwrap())
            .expect("0x402000 is canonical user VA");
        assert_eq!(va.vpn2(), 0);
        assert_eq!(va.vpn1(), 2);
        assert_eq!(va.vpn0(), 2);

        let kernel_va = Sv39Va::canonical(KERNEL_HIGHER_HALF_OFFSET + 0x8020_0000)
            .expect("higher-half kernel VA is canonical");
        assert_eq!(kernel_va.vpn2(), 258);
    }

    #[test]
    fn satp_value_round_trips_mode_asid_and_root_frame() {
        let root = FrameAddress::from_aligned(0x8040_1000).unwrap();
        let satp = SatpValue::sv39(DomainId::new(7), root);
        assert_eq!(satp.mode(), SATP_MODE_SV39);
        assert_eq!(satp.asid(), 7);
        assert_eq!(satp.root_frame(), Some(root));
    }
}
