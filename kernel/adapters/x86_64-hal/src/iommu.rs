//! x86_64 Hardware IOMMU (Intel VT-d / AMD-Vi) DMA remapping table ([`X86Iommu`])
//! implementing `badger-core::Iommu`, with composable *Elegant Objects* decorators
//! ([`VendorTaggedIommu`], [`AuditedX86Iommu`]) and zero-heap [`RingIommuLog`].
//!
//! Pure `#![no_std]`, `#![forbid(unsafe_code)]`, zero-heap.

#![forbid(unsafe_code)]

use badger_core::{
    DmaAccess, DmaStreamId, FrameAddress, IoVirtualPage, Iommu, IommuFault, IommuMapping,
};

/// DMA remapping PTE bit 0: Device Read permission (Intel VT-d SL-PTE / AMD-Vi IR).
pub const DMA_PTE_READ: u64 = 1 << 0;
/// DMA remapping PTE bit 1: Device Write permission (Intel VT-d SL-PTE / AMD-Vi IW).
pub const DMA_PTE_WRITE: u64 = 1 << 1;
/// Physical frame address mask (bits 12..51).
const DMA_PTE_ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// Hardware x86_64 IOMMU silicon vendor discriminator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IommuVendor {
    /// Intel Virtualization Technology for Directed I/O (`DMAR` ACPI table).
    IntelVtd,
    /// AMD I/O Virtualization (`IVRS` ACPI table).
    AmdVi,
}

impl IommuVendor {
    /// Short human-readable label for boot logs.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::IntelVtd => "Intel VT-d (DMAR)",
            Self::AmdVi => "AMD-Vi (IVRS)",
        }
    }
}

/// Immutable 64-bit DMA remapping leaf descriptor (strictly non-executable).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaRemapEntry(u64);

impl DmaRemapEntry {
    /// Empty non-present DMA translation slot.
    pub const INVALID: Self = Self(0);

    /// Encodes a 4 KiB DMA remapping entry for `frame` and `access`.
    #[must_use]
    pub const fn from_mapping(frame: FrameAddress, access: DmaAccess) -> Self {
        let mut bits = frame.raw() & DMA_PTE_ADDR_MASK;
        if access.allows_device_read() {
            bits |= DMA_PTE_READ;
        }
        if access.allows_device_write() {
            bits |= DMA_PTE_WRITE;
        }
        Self(bits)
    }

    /// Raw 64-bit hardware descriptor.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` when device reads are permitted.
    #[must_use]
    pub const fn allows_read(self) -> bool {
        (self.0 & DMA_PTE_READ) != 0
    }

    /// Returns `true` when device writes are permitted.
    #[must_use]
    pub const fn allows_write(self) -> bool {
        (self.0 & DMA_PTE_WRITE) != 0
    }

    /// Extracts the 4 KiB-aligned target physical frame when valid.
    #[must_use]
    pub const fn frame(self) -> Option<FrameAddress> {
        if (self.0 & (DMA_PTE_READ | DMA_PTE_WRITE)) == 0 {
            return None;
        }
        FrameAddress::from_aligned(self.0 & DMA_PTE_ADDR_MASK)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamSlot {
    stream: DmaStreamId,
    iova: IoVirtualPage,
    entry: DmaRemapEntry,
}

/// Zero-heap x86_64 hardware IOMMU managing per-PCI-BDF `DmaStreamId` DMA page tables
/// with IOTLB flush tracking.
pub struct X86Iommu<const MAX_MAPPINGS: usize = 64> {
    slots: [Option<StreamSlot>; MAX_MAPPINGS],
    active_count: usize,
    iotlb_flushes: u64,
    purged_streams: u64,
}

impl<const MAX_MAPPINGS: usize> X86Iommu<MAX_MAPPINGS> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_MAPPINGS],
            active_count: 0,
            iotlb_flushes: 0,
            purged_streams: 0,
        }
    }

    /// Active DMA remapping count across all streams.
    #[must_use]
    pub const fn active_count(&self) -> usize {
        self.active_count
    }

    /// Total IOTLB invalidations performed.
    #[must_use]
    pub const fn iotlb_flushes(&self) -> u64 {
        self.iotlb_flushes
    }

    /// Total streams purged (e.g. on driver crash/quiesce).
    #[must_use]
    pub const fn purged_streams(&self) -> u64 {
        self.purged_streams
    }

    /// Looks up the active [`DmaRemapEntry`] for `(stream, iova)`.
    #[must_use]
    pub fn lookup(&self, stream: DmaStreamId, iova: IoVirtualPage) -> Option<DmaRemapEntry> {
        let mut i = 0;
        while i < MAX_MAPPINGS {
            if let Some(slot) = self.slots[i] {
                if slot.stream == stream && slot.iova == iova {
                    return Some(slot.entry);
                }
            }
            i += 1;
        }
        None
    }
}

impl<const MAX_MAPPINGS: usize> Default for X86Iommu<MAX_MAPPINGS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_MAPPINGS: usize> Iommu for X86Iommu<MAX_MAPPINGS> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        if mapping.iova().is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        if self.lookup(mapping.stream(), mapping.iova()).is_some() {
            return Err(IommuFault::AlreadyMapped);
        }
        let mut i = 0;
        while i < MAX_MAPPINGS {
            if self.slots[i].is_none() {
                self.slots[i] = Some(StreamSlot {
                    stream: mapping.stream(),
                    iova: mapping.iova(),
                    entry: DmaRemapEntry::from_mapping(mapping.frame(), mapping.access()),
                });
                self.active_count += 1;
                return Ok(());
            }
            i += 1;
        }
        Err(IommuFault::TableExhausted)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        let mut i = 0;
        while i < MAX_MAPPINGS {
            if let Some(slot) = self.slots[i] {
                if slot.stream == stream && slot.iova == iova {
                    self.slots[i] = None;
                    self.active_count -= 1;
                    self.iotlb_flushes = self.iotlb_flushes.saturating_add(1);
                    return Ok(());
                }
            }
            i += 1;
        }
        Err(IommuFault::NotMapped)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let mut removed = 0;
        let mut i = 0;
        while i < MAX_MAPPINGS {
            if let Some(slot) = self.slots[i] {
                if slot.stream == stream {
                    self.slots[i] = None;
                    self.active_count -= 1;
                    removed += 1;
                }
            }
            i += 1;
        }
        self.purged_streams = self.purged_streams.saturating_add(1);
        self.iotlb_flushes = self.iotlb_flushes.saturating_add(1);
        Ok(removed)
    }

    fn flush_iotlb(&mut self, _stream: DmaStreamId) -> Result<(), IommuFault> {
        self.iotlb_flushes = self.iotlb_flushes.saturating_add(1);
        Ok(())
    }
}

/// [`Iommu`] decorator tagging an underlying IOMMU with its hardware [`IommuVendor`]
/// (`Intel VT-d` vs `AMD-Vi`) and enforcing strict non-null IOVA validation.
pub struct VendorTaggedIommu<I> {
    origin: I,
    vendor: IommuVendor,
}

impl<I> VendorTaggedIommu<I> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: I, vendor: IommuVendor) -> Self {
        Self { origin, vendor }
    }

    /// Returns the silicon [`IommuVendor`].
    #[must_use]
    pub const fn vendor(&self) -> IommuVendor {
        self.vendor
    }

    /// Borrows the wrapped [`Iommu`].
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.origin
    }
}

impl<I: Iommu> Iommu for VendorTaggedIommu<I> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        if mapping.iova().is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        self.origin.map_device(mapping)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        if iova.is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        self.origin.unmap_device(stream, iova)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        self.origin.purge_stream(stream)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.origin.flush_iotlb(stream)
    }
}

/// Structured audit record emitted by [`AuditedX86Iommu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IommuAuditEvent {
    Mapped {
        stream: DmaStreamId,
        iova: IoVirtualPage,
    },
    Unmapped {
        stream: DmaStreamId,
        iova: IoVirtualPage,
    },
    Purged {
        stream: DmaStreamId,
        removed: usize,
    },
    Flushed {
        stream: DmaStreamId,
    },
}

/// Zero-heap ring buffer recording [`IommuAuditEvent`] entries.
pub struct RingIommuLog<const CAP: usize = 32> {
    entries: [Option<IommuAuditEvent>; CAP],
    write_pos: usize,
    total: u64,
}

impl<const CAP: usize> RingIommuLog<CAP> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; CAP],
            write_pos: 0,
            total: 0,
        }
    }

    /// Appends `event` to the ring buffer, overwriting the oldest entry when full.
    pub fn record(&mut self, event: IommuAuditEvent) {
        if CAP > 0 {
            self.entries[self.write_pos] = Some(event);
            self.write_pos = (self.write_pos + 1) % CAP;
        }
        self.total = self.total.saturating_add(1);
    }

    /// Total audit events recorded since boot.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.total
    }
}

impl<const CAP: usize> Default for RingIommuLog<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

/// [`Iommu`] decorator logging every device map, unmap, stream purge, and IOTLB flush
/// into an encapsulated [`RingIommuLog`].
pub struct AuditedX86Iommu<I, const CAP: usize = 32> {
    origin: I,
    log: RingIommuLog<CAP>,
}

impl<I, const CAP: usize> AuditedX86Iommu<I, CAP> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: I) -> Self {
        Self {
            origin,
            log: RingIommuLog::new(),
        }
    }

    /// Borrows the recorded [`RingIommuLog`].
    #[must_use]
    pub const fn log(&self) -> &RingIommuLog<CAP> {
        &self.log
    }

    /// Borrows the wrapped [`Iommu`].
    #[must_use]
    pub const fn inner(&self) -> &I {
        &self.origin
    }
}

impl<I: Iommu, const CAP: usize> Iommu for AuditedX86Iommu<I, CAP> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        self.origin.map_device(mapping)?;
        self.log.record(IommuAuditEvent::Mapped {
            stream: mapping.stream(),
            iova: mapping.iova(),
        });
        Ok(())
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        self.origin.unmap_device(stream, iova)?;
        self.log.record(IommuAuditEvent::Unmapped { stream, iova });
        Ok(())
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let removed = self.origin.purge_stream(stream)?;
        self.log.record(IommuAuditEvent::Purged { stream, removed });
        Ok(removed)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.origin.flush_iotlb(stream)?;
        self.log.record(IommuAuditEvent::Flushed { stream });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorated_x86_iommu_maps_purges_and_audits_vtd_streams() {
        let mut iommu = AuditedX86Iommu::<_, 16>::new(VendorTaggedIommu::new(
            X86Iommu::<16>::new(),
            IommuVendor::IntelVtd,
        ));
        let stream = DmaStreamId::new(0x0008); // PCI 00:01.0
        let iova = IoVirtualPage::from_aligned(0x1000_0000).unwrap();
        let frame = FrameAddress::from_aligned(0x0040_0000).unwrap();

        iommu
            .map_device(IommuMapping::new(
                stream,
                iova,
                frame,
                DmaAccess::DeviceReadWrite,
            ))
            .unwrap();
        let entry = iommu.inner().inner().lookup(stream, iova).unwrap();
        assert!(entry.allows_read() && entry.allows_write());
        assert_eq!(entry.frame(), Some(frame));

        let removed = iommu.purge_stream(stream).unwrap();
        assert_eq!(removed, 1);
        assert!(iommu.inner().inner().lookup(stream, iova).is_none());
        assert_eq!(iommu.log().total(), 2);
        assert_eq!(iommu.inner().vendor(), IommuVendor::IntelVtd);
    }
}
