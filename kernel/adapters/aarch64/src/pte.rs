#![forbid(unsafe_code)]

use badger_core::{DomainId, FrameAddress, PageAccess, PlatformFault, VirtualPage};

const DESC_VALID_MASK: u64 = 0b11;
const DESC_TABLE_OR_L3_PAGE: u64 = 0b11;
const PTE_FRAME_MASK: u64 = 0x0000_ffff_ffff_f000;

const ATTR_IDX_NORMAL_WBWA: u64 = 0 << 2;
const ATTR_IDX_DEVICE_NGNRNE: u64 = 1 << 2;

const AP_EL1_RW_EL0_NONE: u64 = 0b00 << 6;
const AP_EL1_RW_EL0_RW: u64 = 0b01 << 6;
const AP_EL1_RO_EL0_NONE: u64 = 0b10 << 6;
const AP_EL1_RO_EL0_RO: u64 = 0b11 << 6;
const AP_READ_ONLY_BIT: u64 = 1 << 7;

const SH_OUTER: u64 = 0b10 << 8;
const SH_INNER: u64 = 0b11 << 8;

const AF_ACCESSED: u64 = 1 << 10;
const NG_NON_GLOBAL: u64 = 1 << 11;

const PXN_NEVER: u64 = 1 << 53;
const UXN_NEVER: u64 = 1 << 54;

const TABLE_PXN_HIERARCHICAL: u64 = 1 << 59;
const TABLE_UXN_HIERARCHICAL: u64 = 1 << 60;

const LOWER_VA_CEILING: u64 = 0x0000_ffff_ffff_f000;
const UPPER_VA_FLOOR: u64 = 0xffff_0000_0000_0000;

/// Canonical 48-bit VMSAv8-64 translation realm (`TTBR0_EL1` vs `TTBR1_EL1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableRealm {
    /// Unprivileged/isolated lower half (`0x0000_0000_0000_0000..=0x0000_FFFF_FFFF_FFFF`, `TTBR0_EL1`).
    UserLower,
    /// Privileged `EL1` higher half (`0xFFFF_0000_0000_0000..=0xFFFF_FFFF_FFFF_FFFF`, `TTBR1_EL1`).
    KernelUpper,
}

impl TableRealm {
    /// Resolves the architectural [`TableRealm`] owned by `domain`.
    #[must_use]
    pub const fn of_domain(domain: DomainId) -> Self {
        if domain.raw() == DomainId::KERNEL.raw() {
            Self::KernelUpper
        } else {
            Self::UserLower
        }
    }

    /// Resolves the canonical [`TableRealm`] of `page`, returning `None` for non-canonical VAs.
    #[must_use]
    pub const fn of_page(page: VirtualPage) -> Option<Self> {
        let raw = page.raw();
        if raw <= LOWER_VA_CEILING {
            Some(Self::UserLower)
        } else if raw >= UPPER_VA_FLOOR {
            Some(Self::KernelUpper)
        } else {
            None
        }
    }

    /// Validates that `page` is non-null and resides inside the canonical realm of `domain`.
    pub const fn validate(domain: DomainId, page: VirtualPage) -> Result<Self, PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }
        let expected = Self::of_domain(domain);
        match Self::of_page(page) {
            Some(actual)
                if matches!(
                    (expected, actual),
                    (Self::UserLower, Self::UserLower) | (Self::KernelUpper, Self::KernelUpper)
                ) =>
            {
                Ok(expected)
            }
            _ => Err(PlatformFault::InvalidVirtualAddress),
        }
    }
}

/// Level within an ARMv8-A 4-level (`4 KiB` granule, `48-bit` VA) page-table walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableLevel {
    /// Level 0 (`VA[47:39]`, `512 GiB` per entry).
    L0,
    /// Level 1 (`VA[38:30]`, `1 GiB` per entry).
    L1,
    /// Level 2 (`VA[29:21]`, `2 MiB` per entry).
    L2,
    /// Level 3 (`VA[20:12]`, `4 KiB` leaf page per entry).
    L3,
}

/// Extracted 9-bit `512`-entry table indices `[L0, L1, L2, L3]` for a 4 KiB [`VirtualPage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableWalkIndices {
    slots: [u16; 4],
}

impl TableWalkIndices {
    /// Primary code-free constructor binding precomputed `[L0, L1, L2, L3]` slot indices.
    pub const fn from_slots(slots: [u16; 4]) -> Self {
        Self { slots }
    }

    /// Secondary constructor extracting `[L0, L1, L2, L3]` 9-bit indices from `page`.
    pub const fn from_page(page: VirtualPage) -> Self {
        let va = page.raw();
        Self::from_slots([
            ((va >> 39) & 0x1ff) as u16,
            ((va >> 30) & 0x1ff) as u16,
            ((va >> 21) & 0x1ff) as u16,
            ((va >> 12) & 0x1ff) as u16,
        ])
    }

    /// Returns the `0..512` descriptor slot index for `level`.
    #[must_use]
    pub const fn slot_at(self, level: TableLevel) -> usize {
        match level {
            TableLevel::L0 => self.slots[0] as usize,
            TableLevel::L1 => self.slots[1] as usize,
            TableLevel::L2 => self.slots[2] as usize,
            TableLevel::L3 => self.slots[3] as usize,
        }
    }
}

/// Intermediate VMSAv8-64 `L0` / `L1` / `L2` table entry pointing to a next-level 4 KiB table.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableEntry {
    raw: u64,
}

impl TableEntry {
    /// Unpopulated (`bit[0] == 0`) table entry.
    pub const INVALID: Self = Self { raw: 0 };

    /// Primary code-free constructor wrapping a raw 64-bit hardware entry.
    pub const fn from_raw(raw: u64) -> Self {
        Self { raw }
    }

    /// Secondary constructor linking `next_table` with hierarchical `PXNTable`/`UXNTable` defense.
    pub const fn pointing_to(next_table: FrameAddress, realm: TableRealm) -> Self {
        let xntable = match realm {
            TableRealm::UserLower => TABLE_PXN_HIERARCHICAL,
            TableRealm::KernelUpper => TABLE_UXN_HIERARCHICAL,
        };
        Self::from_raw((next_table.raw() & PTE_FRAME_MASK) | xntable | DESC_TABLE_OR_L3_PAGE)
    }

    /// Returns the linked next-level 4 KiB [`FrameAddress`] if this entry is a valid table pointer.
    #[must_use]
    pub const fn next_table(self) -> Option<FrameAddress> {
        if (self.raw & DESC_VALID_MASK) == DESC_TABLE_OR_L3_PAGE {
            FrameAddress::from_aligned(self.raw & PTE_FRAME_MASK)
        } else {
            None
        }
    }

    /// Returns the encoded 64-bit VMSAv8-64 table entry word.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.raw
    }
}

/// Level-3 (`L3`) VMSAv8-64 4 KiB leaf page entry enforcing strict `W^X` and `EL1`/`EL0` separation.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeafPageEntry {
    raw: u64,
}

impl LeafPageEntry {
    /// Unmapped (`bit[0] == 0`) Level-3 page entry.
    pub const INVALID: Self = Self { raw: 0 };

    /// Primary code-free constructor wrapping a raw 64-bit hardware `L3` entry.
    pub const fn from_raw(raw: u64) -> Self {
        Self { raw }
    }

    /// Secondary constructor encoding `(frame, access, realm)` into a `W^X` `L3` page entry.
    pub const fn for_mapping(frame: FrameAddress, access: PageAccess, realm: TableRealm) -> Self {
        let attr_and_sh = match access {
            PageAccess::ReadOnly | PageAccess::ReadWrite | PageAccess::ReadExecute => {
                ATTR_IDX_NORMAL_WBWA | SH_INNER
            }
            PageAccess::DeviceMmio => ATTR_IDX_DEVICE_NGNRNE | SH_OUTER,
        };

        let (ap, ng, xn) = match (realm, access) {
            (TableRealm::KernelUpper, PageAccess::ReadExecute) => {
                (AP_EL1_RO_EL0_NONE, 0, UXN_NEVER)
            }
            (TableRealm::KernelUpper, PageAccess::ReadOnly) => {
                (AP_EL1_RO_EL0_NONE, 0, PXN_NEVER | UXN_NEVER)
            }
            (TableRealm::KernelUpper, PageAccess::ReadWrite | PageAccess::DeviceMmio) => {
                (AP_EL1_RW_EL0_NONE, 0, PXN_NEVER | UXN_NEVER)
            }
            (TableRealm::UserLower, PageAccess::ReadExecute) => {
                (AP_EL1_RO_EL0_RO, NG_NON_GLOBAL, PXN_NEVER)
            }
            (TableRealm::UserLower, PageAccess::ReadOnly) => {
                (AP_EL1_RO_EL0_RO, NG_NON_GLOBAL, PXN_NEVER | UXN_NEVER)
            }
            (TableRealm::UserLower, PageAccess::ReadWrite | PageAccess::DeviceMmio) => {
                (AP_EL1_RW_EL0_RW, NG_NON_GLOBAL, PXN_NEVER | UXN_NEVER)
            }
        };

        Self::from_raw(
            (frame.raw() & PTE_FRAME_MASK)
                | attr_and_sh
                | ap
                | AF_ACCESSED
                | ng
                | xn
                | DESC_TABLE_OR_L3_PAGE,
        )
    }

    /// Returns `true` when this `L3` entry represents an active 4 KiB page translation.
    #[must_use]
    pub const fn is_valid(self) -> bool {
        (self.raw & DESC_VALID_MASK) == DESC_TABLE_OR_L3_PAGE
    }

    /// Returns `true` iff this entry is never simultaneously writable and executable (`W^X`)
    /// and never simultaneously executable at both `EL1` and `EL0`.
    #[must_use]
    pub const fn satisfies_wx(self) -> bool {
        if !self.is_valid() {
            return true;
        }
        let writable = (self.raw & AP_READ_ONLY_BIT) == 0;
        let el1_exec = (self.raw & PXN_NEVER) == 0;
        let el0_exec = (self.raw & UXN_NEVER) == 0;
        !(writable && (el1_exec || el0_exec)) && !(el1_exec && el0_exec)
    }

    /// Returns the raw 64-bit VMSAv8-64 `L3` entry word.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.raw
    }
}

// Compile-time proof that all 8 `(TableRealm, PageAccess)` encodings satisfy strict `W^X`
// and `EL1` XOR `EL0` execution separation:
const _: () = {
    let f = FrameAddress::from_frame_index(1);
    assert!(LeafPageEntry::INVALID.satisfies_wx());
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadOnly, TableRealm::KernelUpper).satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadWrite, TableRealm::KernelUpper)
            .satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadExecute, TableRealm::KernelUpper)
            .satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::DeviceMmio, TableRealm::KernelUpper)
            .satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadOnly, TableRealm::UserLower).satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadWrite, TableRealm::UserLower).satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::ReadExecute, TableRealm::UserLower)
            .satisfies_wx()
    );
    assert!(
        LeafPageEntry::for_mapping(f, PageAccess::DeviceMmio, TableRealm::UserLower).satisfies_wx()
    );
};
