#![forbid(unsafe_code)]

use badger_core::{
    Console, DmaAccess, DmaStreamId, FrameAddress, IoVirtualPage, Iommu, IommuFault, IommuMapping,
    Kernel, SafeIommu, Scribe, TaggedConsole,
};

const DESC_VALID_MASK: u64 = 0b11;
const DESC_TABLE_OR_L3_PAGE: u64 = 0b11;
const PTE_FRAME_MASK: u64 = 0x0000_ffff_ffff_f000;

const ATTR_IDX_NORMAL_WBWA: u64 = 0 << 2;
const AP_RW: u64 = 0b01 << 6;
const AP_RO: u64 = 0b11 << 6;
const AP_READ_ONLY_BIT: u64 = 1 << 7;
const SH_INNER: u64 = 0b11 << 8;
const AF_ACCESSED: u64 = 1 << 10;
const NG_NON_GLOBAL: u64 = 1 << 11;
const PXN_NEVER: u64 = 1 << 53;
const UXN_NEVER: u64 = 1 << 54;
const TABLE_PXN_HIERARCHICAL: u64 = 1 << 59;
const TABLE_UXN_HIERARCHICAL: u64 = 1 << 60;

/// 4-level (`L0..L3`) 9-bit table walk indices extracted from a 48-bit [`IoVirtualPage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IovaWalkIndices {
    slots: [usize; 4],
}

impl IovaWalkIndices {
    const fn from_iova(iova: IoVirtualPage) -> Self {
        let addr = iova.raw();
        Self {
            slots: [
                ((addr >> 39) & 0x1ff) as usize,
                ((addr >> 30) & 0x1ff) as usize,
                ((addr >> 21) & 0x1ff) as usize,
                ((addr >> 12) & 0x1ff) as usize,
            ],
        }
    }

    const fn l0(self) -> usize {
        self.slots[0]
    }

    const fn l1(self) -> usize {
        self.slots[1]
    }

    const fn l2(self) -> usize {
        self.slots[2]
    }

    const fn l3(self) -> usize {
        self.slots[3]
    }
}

/// ARM SMMUv3 Stage-1 VMSAv8-64 64-bit page-table descriptor (`4 KiB` granule).
///
/// Strictly non-executable (`PXN | UXN` always set): DMA bus-master devices can never
/// fetch CPU instructions through SMMU Stage-1 translations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmmuStage1Descriptor(u64);

impl SmmuStage1Descriptor {
    /// Invalid / unmapped descriptor (`0x0`).
    pub const INVALID: Self = Self(0);

    /// Encodes a non-leaf Stage-1 table descriptor pointing to `next_table_index` with
    /// hierarchical `PXN | UXN` execution lockouts.
    #[must_use]
    pub const fn table_link(next_table_index: usize) -> Self {
        // Store table pool index in bits [47:12] so the arena stays 100% `#![forbid(unsafe_code)]`.
        let encoded_idx = ((next_table_index as u64) << 12) & PTE_FRAME_MASK;
        Self(encoded_idx | TABLE_PXN_HIERARCHICAL | TABLE_UXN_HIERARCHICAL | DESC_TABLE_OR_L3_PAGE)
    }

    /// Encodes a 4 KiB L3 leaf Stage-1 DMA descriptor for `(frame, access)`.
    #[must_use]
    pub const fn leaf_page(frame: FrameAddress, access: DmaAccess) -> Self {
        let ap_bits = match access {
            DmaAccess::DeviceReadOnly => AP_RO,
            DmaAccess::DeviceWriteOnly | DmaAccess::DeviceReadWrite => AP_RW,
        };
        let raw = (frame.raw() & PTE_FRAME_MASK)
            | ATTR_IDX_NORMAL_WBWA
            | ap_bits
            | SH_INNER
            | AF_ACCESSED
            | NG_NON_GLOBAL
            | PXN_NEVER
            | UXN_NEVER
            | DESC_TABLE_OR_L3_PAGE;
        Self(raw)
    }

    /// Returns `true` when this descriptor is valid (`bits[1:0] == 0b11`).
    #[must_use]
    pub const fn is_valid(self) -> bool {
        (self.0 & DESC_VALID_MASK) == DESC_TABLE_OR_L3_PAGE
    }

    /// Returns `true` when this leaf descriptor marks the page read-only (`AP[7] == 1`).
    #[must_use]
    pub const fn is_read_only(self) -> bool {
        (self.0 & AP_READ_ONLY_BIT) != 0
    }

    /// Returns `true` when both `PXN` and `UXN` non-execute bits are enforced.
    #[must_use]
    pub const fn is_non_executable(self) -> bool {
        (self.0 & (PXN_NEVER | UXN_NEVER)) == (PXN_NEVER | UXN_NEVER)
    }

    /// Extracts the child table pool index from a valid non-leaf table descriptor.
    #[must_use]
    const fn next_table_index(self) -> usize {
        ((self.0 & PTE_FRAME_MASK) >> 12) as usize
    }

    /// Extracts the physical [`FrameAddress`] from a valid L3 leaf descriptor.
    #[must_use]
    pub const fn output_frame(self) -> Option<FrameAddress> {
        if self.is_valid() {
            FrameAddress::from_aligned(self.0 & PTE_FRAME_MASK)
        } else {
            None
        }
    }
}

/// 512-entry, 4 KiB-aligned ARM SMMUv3 Stage-1 translation table.
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct SmmuTable {
    entries: [SmmuStage1Descriptor; 512],
}

impl SmmuTable {
    const fn empty() -> Self {
        Self {
            entries: [SmmuStage1Descriptor::INVALID; 512],
        }
    }
}

/// Per-`DmaStreamId` ARM SMMUv3 Stream Table Entry (STE) state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StreamEntry {
    /// Stream is aborted (all DMA transactions fault cleanly).
    Abort,
    /// Stream translates DMA transactions through Stage-1 root table `l0_table`.
    Stage1 {
        l0_table: usize,
        active_mappings: usize,
    },
}

/// Pure-Rust (`#![forbid(unsafe_code)]`) ARM SMMUv3 Stage-1 device page-table implementation
/// of [`badger_core::Iommu`] using 4-level (`L0 -> L1 -> L2 -> L3`) VMSAv8-64 descriptors.
pub struct Aarch64Smmu<const MAX_STREAMS: usize, const MAX_TABLES: usize> {
    streams: [StreamEntry; MAX_STREAMS],
    tables: [SmmuTable; MAX_TABLES],
    table_in_use: [bool; MAX_TABLES],
    iotlb_flushes: usize,
}

impl<const MAX_STREAMS: usize, const MAX_TABLES: usize> Aarch64Smmu<MAX_STREAMS, MAX_TABLES> {
    /// Primary code-free constructor creating an SMMU with all streams initially in `Abort` mode.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            streams: [StreamEntry::Abort; MAX_STREAMS],
            tables: [SmmuTable::empty(); MAX_TABLES],
            table_in_use: [false; MAX_TABLES],
            iotlb_flushes: 0,
        }
    }

    fn alloc_table(&mut self) -> Result<usize, IommuFault> {
        let idx = self
            .table_in_use
            .iter()
            .position(|&used| !used)
            .ok_or(IommuFault::TableExhausted)?;
        self.table_in_use[idx] = true;
        self.tables[idx] = SmmuTable::empty();
        Ok(idx)
    }

    fn reclaim_stream_tables(&mut self, l0: usize) {
        for slot0 in 0..512 {
            let d0 = self.tables[l0].entries[slot0];
            if !d0.is_valid() {
                continue;
            }
            let l1 = d0.next_table_index();
            for slot1 in 0..512 {
                let d1 = self.tables[l1].entries[slot1];
                if !d1.is_valid() {
                    continue;
                }
                let l2 = d1.next_table_index();
                for slot2 in 0..512 {
                    let d2 = self.tables[l2].entries[slot2];
                    if !d2.is_valid() {
                        continue;
                    }
                    let l3 = d2.next_table_index();
                    self.tables[l3] = SmmuTable::empty();
                    self.table_in_use[l3] = false;
                }
                self.tables[l2] = SmmuTable::empty();
                self.table_in_use[l2] = false;
            }
            self.tables[l1] = SmmuTable::empty();
            self.table_in_use[l1] = false;
        }
        self.tables[l0] = SmmuTable::empty();
        self.table_in_use[l0] = false;
    }

    fn ensure_next_table(&mut self, table_idx: usize, slot: usize) -> Result<usize, IommuFault> {
        let entry = self.tables[table_idx].entries[slot];
        if entry.is_valid() {
            return Ok(entry.next_table_index());
        }
        let child = self.alloc_table()?;
        self.tables[table_idx].entries[slot] = SmmuStage1Descriptor::table_link(child);
        Ok(child)
    }

    fn walk_existing_l3(
        &self,
        l0_table: usize,
        walk: IovaWalkIndices,
    ) -> Option<(usize, SmmuStage1Descriptor)> {
        let d0 = self.tables[l0_table].entries[walk.l0()];
        if !d0.is_valid() {
            return None;
        }
        let l1 = d0.next_table_index();
        let d1 = self.tables[l1].entries[walk.l1()];
        if !d1.is_valid() {
            return None;
        }
        let l2 = d1.next_table_index();
        let d2 = self.tables[l2].entries[walk.l2()];
        if !d2.is_valid() {
            return None;
        }
        let l3 = d2.next_table_index();
        Some((l3, self.tables[l3].entries[walk.l3()]))
    }

    /// Resolves the installed Stage-1 leaf descriptor for `(stream, iova)`, if valid.
    #[must_use]
    pub fn resolve(
        &self,
        stream: DmaStreamId,
        iova: IoVirtualPage,
    ) -> Option<SmmuStage1Descriptor> {
        let idx = usize::from(stream.raw());
        if idx >= MAX_STREAMS {
            return None;
        }
        let StreamEntry::Stage1 { l0_table, .. } = self.streams[idx] else {
            return None;
        };
        let walk = IovaWalkIndices::from_iova(iova);
        let (_, leaf) = self.walk_existing_l3(l0_table, walk)?;
        leaf.is_valid().then_some(leaf)
    }

    /// Returns the number of IOTLB invalidations performed.
    #[must_use]
    pub const fn iotlb_flushes(&self) -> usize {
        self.iotlb_flushes
    }
}

impl<const MAX_STREAMS: usize, const MAX_TABLES: usize> Iommu
    for Aarch64Smmu<MAX_STREAMS, MAX_TABLES>
{
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        if mapping.iova().is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        let s_idx = usize::from(mapping.stream().raw());
        if s_idx >= MAX_STREAMS {
            return Err(IommuFault::StreamOutOfRange);
        }

        let l0 = match self.streams[s_idx] {
            StreamEntry::Stage1 { l0_table, .. } => l0_table,
            StreamEntry::Abort => {
                let root = self.alloc_table()?;
                self.streams[s_idx] = StreamEntry::Stage1 {
                    l0_table: root,
                    active_mappings: 0,
                };
                root
            }
        };

        let walk = IovaWalkIndices::from_iova(mapping.iova());
        let l1 = self.ensure_next_table(l0, walk.l0())?;
        let l2 = self.ensure_next_table(l1, walk.l1())?;
        let l3 = self.ensure_next_table(l2, walk.l2())?;

        if self.tables[l3].entries[walk.l3()].is_valid() {
            return Err(IommuFault::AlreadyMapped);
        }

        self.tables[l3].entries[walk.l3()] =
            SmmuStage1Descriptor::leaf_page(mapping.frame(), mapping.access());
        if let StreamEntry::Stage1 {
            active_mappings, ..
        } = &mut self.streams[s_idx]
        {
            *active_mappings += 1;
        }
        Ok(())
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        if iova.is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        let s_idx = usize::from(stream.raw());
        if s_idx >= MAX_STREAMS {
            return Err(IommuFault::StreamOutOfRange);
        }
        let StreamEntry::Stage1 { l0_table, .. } = self.streams[s_idx] else {
            return Err(IommuFault::NotMapped);
        };

        let walk = IovaWalkIndices::from_iova(iova);
        let Some((l3, leaf)) = self.walk_existing_l3(l0_table, walk) else {
            return Err(IommuFault::NotMapped);
        };
        if !leaf.is_valid() {
            return Err(IommuFault::NotMapped);
        }

        self.tables[l3].entries[walk.l3()] = SmmuStage1Descriptor::INVALID;
        if let StreamEntry::Stage1 {
            active_mappings, ..
        } = &mut self.streams[s_idx]
        {
            *active_mappings = active_mappings.saturating_sub(1);
        }
        Ok(())
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let s_idx = usize::from(stream.raw());
        if s_idx >= MAX_STREAMS {
            return Err(IommuFault::StreamOutOfRange);
        }
        let removed = match self.streams[s_idx] {
            StreamEntry::Abort => 0,
            StreamEntry::Stage1 {
                l0_table,
                active_mappings,
            } => {
                self.reclaim_stream_tables(l0_table);
                self.streams[s_idx] = StreamEntry::Abort;
                active_mappings
            }
        };
        self.iotlb_flushes += 1;
        Ok(removed)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        if usize::from(stream.raw()) >= MAX_STREAMS {
            return Err(IommuFault::StreamOutOfRange);
        }
        self.iotlb_flushes += 1;
        Ok(())
    }
}

/// Boot-time [`Kernel`] decorator verifying ARM SMMUv3 Stage-1 4-level VMSAv8-64 device page
/// tables (`PXN | UXN`, read-only vs read-write, unmap, IOTLB flush, and crash stream purge)
/// before entering the steady-state kernel loop.
pub struct VerifiedSmmu<K> {
    origin: K,
}

impl<K> VerifiedSmmu<K> {
    /// Primary code-free constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: K) -> Self {
        Self { origin }
    }

    #[inline(never)]
    fn verify_stage1_tables(console: &mut dyn Console) {
        let mut raw = Aarch64Smmu::<2, 4>::new();
        let stream = DmaStreamId::new(0);
        let iova_ro = IoVirtualPage::from_aligned(0x0010_0000).expect("aligned IOVA");
        let iova_rw = IoVirtualPage::from_aligned(0x0010_1000).expect("aligned IOVA");
        let f_ro = FrameAddress::from_aligned(0x4200_0000).expect("aligned frame");
        let f_rw = FrameAddress::from_aligned(0x4200_1000).expect("aligned frame");

        {
            let mut smmu = SafeIommu::new(2, 4, &mut raw);
            smmu.map_device(IommuMapping::new(
                stream,
                iova_ro,
                f_ro,
                DmaAccess::DeviceReadOnly,
            ))
            .expect("SMMU RO map failed");
            smmu.map_device(IommuMapping::new(
                stream,
                iova_rw,
                f_rw,
                DmaAccess::DeviceReadWrite,
            ))
            .expect("SMMU RW map failed");
            smmu.flush_iotlb(stream).expect("SMMU IOTLB flush failed");
        }

        let ro_desc = raw
            .resolve(stream, iova_ro)
            .expect("missing SMMU RO descriptor");
        let rw_desc = raw
            .resolve(stream, iova_rw)
            .expect("missing SMMU RW descriptor");
        assert!(ro_desc.is_non_executable() && ro_desc.is_read_only());
        assert_eq!(ro_desc.output_frame(), Some(f_ro));
        assert!(rw_desc.is_non_executable() && !rw_desc.is_read_only());
        assert_eq!(rw_desc.output_frame(), Some(f_rw));

        raw.unmap_device(stream, iova_ro)
            .expect("SMMU RO unmap failed");
        assert!(raw.resolve(stream, iova_ro).is_none());
        assert_eq!(raw.purge_stream(stream), Ok(1));
        assert!(raw.resolve(stream, iova_rw).is_none());
        // Verify reclaimed L0..L3 tables allow re-mapping on the exact same 4-table pool:
        raw.map_device(IommuMapping::new(
            stream,
            iova_rw,
            f_rw,
            DmaAccess::DeviceReadWrite,
        ))
        .expect("SMMU remap after table reclamation failed");
        assert_eq!(raw.purge_stream(stream), Ok(1));
        assert_eq!(raw.iotlb_flushes(), 3);

        Scribe::new(TaggedConsole::new(console, "[SMMU] "))
            .println("ARM SMMUv3 Stage-1 4-level device page tables verified (PXN/UXN, purge)");
    }
}

impl<K: Kernel> Kernel for VerifiedSmmu<K> {
    type Live = K::Live;

    fn boot(self, console: &mut dyn Console) -> Self::Live {
        Self::verify_stage1_tables(console);
        self.origin.boot(console)
    }
}
