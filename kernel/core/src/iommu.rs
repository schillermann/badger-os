use core::fmt;

use crate::captable::DmaStreamId;
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::FrameAddress;

/// Architectural 4 KiB-aligned I/O Virtual Address (IOVA) seen by a bus-master DMA device
/// behind a hardware IOMMU / ARM SMMU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IoVirtualPage(u64);

impl IoVirtualPage {
    /// Sentinel null IOVA (`0x0`), forbidden from device page-table mappings.
    pub const NULL: Self = Self(0);

    /// Constructs a validated 4 KiB-aligned [`IoVirtualPage`], returning `None` if unaligned.
    #[must_use]
    pub const fn from_aligned(addr: u64) -> Option<Self> {
        if addr & (FrameAddress::SIZE - 1) == 0 {
            Some(Self(addr))
        } else {
            None
        }
    }

    /// Constructs an [`IoVirtualPage`] from a 4 KiB page index.
    #[must_use]
    pub const fn from_page_index(index: u64) -> Self {
        Self(index << 12)
    }

    /// Returns the raw 4 KiB-aligned IOVA byte address.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` when this IOVA is the forbidden null guard page (`0x0`).
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for IoVirtualPage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "iova({:#014x})", self.0)
    }
}

/// Device-side IOMMU / SMMU memory access permissions.
///
/// Strictly non-executable: DMA bus-masters can never fetch CPU instructions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DmaAccess {
    /// Device may only read from the mapped RAM frame (`Memory -> Device`).
    DeviceReadOnly,
    /// Device may only write into the mapped RAM frame (`Device -> Memory`).
    DeviceWriteOnly,
    /// Device may both read and write the mapped RAM frame (`Bidirectional`).
    DeviceReadWrite,
}

impl DmaAccess {
    /// Encodes this permission into its 8-bit ABI representation.
    #[must_use]
    pub const fn to_abi_byte(self) -> u8 {
        match self {
            Self::DeviceReadOnly => 1,
            Self::DeviceWriteOnly => 2,
            Self::DeviceReadWrite => 3,
        }
    }

    /// Decodes an 8-bit ABI byte into a [`DmaAccess`], returning `None` for invalid values.
    #[must_use]
    pub const fn from_abi_byte(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::DeviceReadOnly),
            2 => Some(Self::DeviceWriteOnly),
            3 => Some(Self::DeviceReadWrite),
            _ => None,
        }
    }

    /// Returns `true` when the device is permitted to read from the mapped frame.
    #[must_use]
    pub const fn allows_device_read(self) -> bool {
        matches!(self, Self::DeviceReadOnly | Self::DeviceReadWrite)
    }

    /// Returns `true` when the device is permitted to write into the mapped frame.
    #[must_use]
    pub const fn allows_device_write(self) -> bool {
        matches!(self, Self::DeviceWriteOnly | Self::DeviceReadWrite)
    }
}

impl fmt::Display for DmaAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DeviceReadOnly => f.write_str("DMA-R"),
            Self::DeviceWriteOnly => f.write_str("DMA-W"),
            Self::DeviceReadWrite => f.write_str("DMA-RW"),
        }
    }
}

/// Immutable value object describing a single 4 KiB device translation inside an [`Iommu`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IommuMapping {
    stream: DmaStreamId,
    iova: IoVirtualPage,
    frame: FrameAddress,
    access: DmaAccess,
}

impl IommuMapping {
    /// Primary code-free constructor binding `stream`, `iova`, `frame`, and `access`.
    #[must_use]
    pub const fn new(
        stream: DmaStreamId,
        iova: IoVirtualPage,
        frame: FrameAddress,
        access: DmaAccess,
    ) -> Self {
        Self {
            stream,
            iova,
            frame,
            access,
        }
    }

    /// Returns the target hardware [`DmaStreamId`].
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the mapped 4 KiB device [`IoVirtualPage`].
    #[must_use]
    pub const fn iova(self) -> IoVirtualPage {
        self.iova
    }

    /// Returns the backing 4 KiB physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }

    /// Returns the device-side [`DmaAccess`] permissions.
    #[must_use]
    pub const fn access(self) -> DmaAccess {
        self.access
    }
}

impl fmt::Display for IommuMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "iommu(stream={}, iova={:#x} -> frame={:#x}, {})",
            self.stream.raw(),
            self.iova.raw(),
            self.frame.raw(),
            self.access
        )
    }
}

/// Failure reason returned by [`Iommu`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IommuFault {
    /// Hardware board lacks an IOMMU / ARM SMMU (`IommuSupport::Absent`).
    NotPresent,
    /// Target [`DmaStreamId`] exceeds [`BoundedStreamIommu`]'s supported stream table ceiling.
    StreamOutOfRange,
    /// Attempted to map the null IOVA guard page (`0x0`).
    NullIovaForbidden,
    /// Backing IOMMU / SMMU page-table pool is exhausted.
    TableExhausted,
    /// An active device translation already occupies `(stream, iova)`.
    AlreadyMapped,
    /// No active device translation exists at `(stream, iova)`.
    NotMapped,
    /// IOMMU has been sealed against new mappings by [`SealedIommu`].
    Sealed,
    /// Active device mapping count reached [`CappedIommu`]'s configured ceiling.
    QuotaExceeded,
}

impl fmt::Display for IommuFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPresent => f.write_str("hardware IOMMU/SMMU not present"),
            Self::StreamOutOfRange => f.write_str("DMA stream ID out of IOMMU range"),
            Self::NullIovaForbidden => f.write_str("null IOVA guard page mapping forbidden"),
            Self::TableExhausted => f.write_str("IOMMU page-table pool exhausted"),
            Self::AlreadyMapped => f.write_str("IOVA already mapped in IOMMU stream"),
            Self::NotMapped => f.write_str("IOVA not mapped in IOMMU stream"),
            Self::Sealed => f.write_str("IOMMU is sealed against new mappings"),
            Self::QuotaExceeded => f.write_str("IOMMU active mapping quota exceeded"),
        }
    }
}

/// Hardware-blind IOMMU / ARM SMMU device page-table contract (`docs/ARCHITECTURE.md` §6.3).
///
/// Strictly 4 methods (`< 5` per *Elegant Objects* §3.1) and composable with
/// [`BoundedStreamIommu`], [`CappedIommu`], [`SealedIommu`], [`CountedIommu`],
/// [`TracedIommu`], and [`SafeIommu`].
pub trait Iommu {
    /// Installs a 4 KiB device page-table translation for `mapping.stream()`.
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault>;

    /// Removes the 4 KiB device translation at `(stream, iova)`.
    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault>;

    /// Tears down all device translations for `stream` (e.g. on driver crash/quiesce) and
    /// invalidates its IOTLB, returning the number of mappings removed.
    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault>;

    /// Invalidates cached IOTLB entries for `stream`.
    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault>;
}

impl<I: Iommu + ?Sized> Iommu for &mut I {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        (**self).map_device(mapping)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        (**self).unmap_device(stream, iova)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        (**self).purge_stream(stream)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        (**self).flush_iotlb(stream)
    }
}

/// Honest zero-sized [`Iommu`] representing silicon without hardware DMA translation
/// (e.g. Raspberry Pi 3/4), failing fast with [`IommuFault::NotPresent`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbsentIommu;

impl AbsentIommu {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl Iommu for AbsentIommu {
    fn map_device(&mut self, _mapping: IommuMapping) -> Result<(), IommuFault> {
        Err(IommuFault::NotPresent)
    }

    fn unmap_device(
        &mut self,
        _stream: DmaStreamId,
        _iova: IoVirtualPage,
    ) -> Result<(), IommuFault> {
        Err(IommuFault::NotPresent)
    }

    fn purge_stream(&mut self, _stream: DmaStreamId) -> Result<usize, IommuFault> {
        Err(IommuFault::NotPresent)
    }

    fn flush_iotlb(&mut self, _stream: DmaStreamId) -> Result<(), IommuFault> {
        Err(IommuFault::NotPresent)
    }
}

/// [`Iommu`] decorator enforcing `stream.raw() < max_streams` and non-null [`IoVirtualPage`].
pub struct BoundedStreamIommu<I> {
    max_streams: u16,
    origin: I,
}

impl<I> BoundedStreamIommu<I> {
    /// Primary code-free constructor binding `max_streams` and `origin`.
    #[must_use]
    pub const fn new(max_streams: u16, origin: I) -> Self {
        Self {
            max_streams,
            origin,
        }
    }

    const fn check_stream(&self, stream: DmaStreamId) -> Result<(), IommuFault> {
        if stream.raw() < self.max_streams {
            Ok(())
        } else {
            Err(IommuFault::StreamOutOfRange)
        }
    }
}

impl<I: Iommu> Iommu for BoundedStreamIommu<I> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        self.check_stream(mapping.stream())?;
        if mapping.iova().is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        self.origin.map_device(mapping)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        self.check_stream(stream)?;
        if iova.is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        self.origin.unmap_device(stream, iova)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        self.check_stream(stream)?;
        self.origin.purge_stream(stream)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.check_stream(stream)?;
        self.origin.flush_iotlb(stream)
    }
}

/// [`Iommu`] decorator bounding the total number of simultaneous active device mappings.
pub struct CappedIommu<I> {
    active: usize,
    limit: usize,
    origin: I,
}

impl<I> CappedIommu<I> {
    /// Primary code-free constructor binding `active`, `limit`, and `origin`.
    #[must_use]
    pub const fn with_active(active: usize, limit: usize, origin: I) -> Self {
        Self {
            active,
            limit,
            origin,
        }
    }

    /// Secondary code-free constructor starting with zero active mappings.
    #[must_use]
    pub const fn new(limit: usize, origin: I) -> Self {
        Self::with_active(0, limit, origin)
    }

    /// Returns the number of active device translations tracked by this decorator.
    #[must_use]
    pub const fn active_mappings(&self) -> usize {
        self.active
    }
}

impl<I: Iommu> Iommu for CappedIommu<I> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        if self.active >= self.limit {
            return Err(IommuFault::QuotaExceeded);
        }
        self.origin.map_device(mapping)?;
        self.active += 1;
        Ok(())
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        self.origin.unmap_device(stream, iova)?;
        self.active = self.active.saturating_sub(1);
        Ok(())
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let removed = self.origin.purge_stream(stream)?;
        self.active = self.active.saturating_sub(removed);
        Ok(removed)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.origin.flush_iotlb(stream)
    }
}

/// [`Iommu`] decorator freezing new [`Iommu::map_device`] installations while permitting
/// `unmap_device`, `purge_stream`, and `flush_iotlb` so crash teardown always succeeds.
pub struct SealedIommu<I> {
    origin: I,
}

impl<I> SealedIommu<I> {
    /// Primary code-free constructor sealing `origin` against new device mappings.
    #[must_use]
    pub const fn new(origin: I) -> Self {
        Self { origin }
    }
}

impl<I: Iommu> Iommu for SealedIommu<I> {
    fn map_device(&mut self, _mapping: IommuMapping) -> Result<(), IommuFault> {
        Err(IommuFault::Sealed)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        self.origin.unmap_device(stream, iova)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        self.origin.purge_stream(stream)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.origin.flush_iotlb(stream)
    }
}

/// Telemetry counters accumulated by [`CountedIommu`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IommuCounts {
    mapped: usize,
    unmapped: usize,
    purged_streams: usize,
    purged_entries: usize,
    flushed: usize,
    faulted: usize,
}

impl IommuCounts {
    /// Primary code-free constructor with zeroed counters.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            mapped: 0,
            unmapped: 0,
            purged_streams: 0,
            purged_entries: 0,
            flushed: 0,
            faulted: 0,
        }
    }

    /// Number of successful `map_device` calls.
    #[must_use]
    pub const fn mapped(self) -> usize {
        self.mapped
    }

    /// Number of successful `unmap_device` calls.
    #[must_use]
    pub const fn unmapped(self) -> usize {
        self.unmapped
    }

    /// Number of successful `purge_stream` calls.
    #[must_use]
    pub const fn purged_streams(self) -> usize {
        self.purged_streams
    }

    /// Total device translations torn down across `purge_stream` calls.
    #[must_use]
    pub const fn purged_entries(self) -> usize {
        self.purged_entries
    }

    /// Number of successful `flush_iotlb` calls.
    #[must_use]
    pub const fn flushed(self) -> usize {
        self.flushed
    }

    /// Number of failed IOMMU operations.
    #[must_use]
    pub const fn faulted(self) -> usize {
        self.faulted
    }
}

/// [`Iommu`] telemetry decorator accumulating operation counts into [`IommuCounts`].
pub struct CountedIommu<'a, I> {
    counts: &'a mut IommuCounts,
    origin: I,
}

impl<'a, I> CountedIommu<'a, I> {
    /// Primary code-free constructor binding `counts` and `origin`.
    pub const fn new(counts: &'a mut IommuCounts, origin: I) -> Self {
        Self { counts, origin }
    }
}

impl<I: Iommu> Iommu for CountedIommu<'_, I> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        let res = self.origin.map_device(mapping);
        if res.is_ok() {
            self.counts.mapped += 1;
        } else {
            self.counts.faulted += 1;
        }
        res
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        let res = self.origin.unmap_device(stream, iova);
        if res.is_ok() {
            self.counts.unmapped += 1;
        } else {
            self.counts.faulted += 1;
        }
        res
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let res = self.origin.purge_stream(stream);
        match res {
            Ok(removed) => {
                self.counts.purged_streams += 1;
                self.counts.purged_entries += removed;
            }
            Err(_) => self.counts.faulted += 1,
        }
        res
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        let res = self.origin.flush_iotlb(stream);
        if res.is_ok() {
            self.counts.flushed += 1;
        } else {
            self.counts.faulted += 1;
        }
        res
    }
}

/// Diagnostic [`Iommu`] decorator logging every device page-table operation to a [`Console`].
pub struct TracedIommu<I, C> {
    origin: I,
    console: C,
}

impl<I, C> TracedIommu<I, C> {
    /// Primary code-free constructor binding `origin` and `console`.
    #[must_use]
    pub const fn new(origin: I, console: C) -> Self {
        Self { origin, console }
    }
}

impl<I: Iommu, C: Console> Iommu for TracedIommu<I, C> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        let res = self.origin.map_device(mapping);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IOMMU] "))
            .inscribe_line(format_args!("map {mapping} -> {res:?}"));
        res
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        let res = self.origin.unmap_device(stream, iova);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IOMMU] ")).inscribe_line(format_args!(
            "unmap(stream={}, iova={:#x}) -> {res:?}",
            stream.raw(),
            iova.raw()
        ));
        res
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let res = self.origin.purge_stream(stream);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IOMMU] "))
            .inscribe_line(format_args!("purge(stream={}) -> {res:?}", stream.raw()));
        res
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        let res = self.origin.flush_iotlb(stream);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IOMMU] ")).inscribe_line(format_args!(
            "flush_iotlb(stream={}) -> {res:?}",
            stream.raw()
        ));
        res
    }
}

/// Cohesive *Elegant Objects* **Envelope** composing [`BoundedStreamIommu`] and [`CappedIommu`].
pub struct SafeIommu<I> {
    inner: BoundedStreamIommu<CappedIommu<I>>,
}

impl<I> SafeIommu<I> {
    /// Primary code-free constructor wrapping `origin` with stream and active-mapping bounds.
    #[must_use]
    pub const fn new(max_streams: u16, max_mappings: usize, origin: I) -> Self {
        Self {
            inner: BoundedStreamIommu::new(max_streams, CappedIommu::new(max_mappings, origin)),
        }
    }
}

impl<I: Iommu> Iommu for SafeIommu<I> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        self.inner.map_device(mapping)
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        self.inner.unmap_device(stream, iova)
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        self.inner.purge_stream(stream)
    }

    fn flush_iotlb(&mut self, stream: DmaStreamId) -> Result<(), IommuFault> {
        self.inner.flush_iotlb(stream)
    }
}

/// First-class deterministic fake [`Iommu`] (`FakeIommu`) for `no_std` unit tests and simulation.
pub struct FakeIommu<const MAX_MAPPINGS: usize> {
    entries: [Option<IommuMapping>; MAX_MAPPINGS],
    iotlb_flushes: usize,
    stream_purges: usize,
}

impl<const MAX_MAPPINGS: usize> FakeIommu<MAX_MAPPINGS> {
    /// Primary code-free constructor creating an empty IOMMU table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [None; MAX_MAPPINGS],
            iotlb_flushes: 0,
            stream_purges: 0,
        }
    }

    /// Looks up the active [`IommuMapping`] for `(stream, iova)`, if present.
    #[must_use]
    pub fn mapping_at(&self, stream: DmaStreamId, iova: IoVirtualPage) -> Option<IommuMapping> {
        self.entries
            .iter()
            .flatten()
            .copied()
            .find(|m| m.stream() == stream && m.iova() == iova)
    }

    /// Returns the number of active device translations currently installed.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.entries.iter().filter(|e| e.is_some()).count()
    }

    /// Returns the total number of IOTLB invalidations performed.
    #[must_use]
    pub const fn iotlb_flushes(&self) -> usize {
        self.iotlb_flushes
    }

    /// Returns the total number of full stream purges performed.
    #[must_use]
    pub const fn stream_purges(&self) -> usize {
        self.stream_purges
    }
}

impl<const MAX_MAPPINGS: usize> Default for FakeIommu<MAX_MAPPINGS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_MAPPINGS: usize> Iommu for FakeIommu<MAX_MAPPINGS> {
    fn map_device(&mut self, mapping: IommuMapping) -> Result<(), IommuFault> {
        if mapping.iova().is_null() {
            return Err(IommuFault::NullIovaForbidden);
        }
        if self.mapping_at(mapping.stream(), mapping.iova()).is_some() {
            return Err(IommuFault::AlreadyMapped);
        }
        let free = self
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(IommuFault::TableExhausted)?;
        self.entries[free] = Some(mapping);
        Ok(())
    }

    fn unmap_device(&mut self, stream: DmaStreamId, iova: IoVirtualPage) -> Result<(), IommuFault> {
        let slot = self
            .entries
            .iter()
            .position(|entry| matches!(entry, Some(m) if m.stream() == stream && m.iova() == iova))
            .ok_or(IommuFault::NotMapped)?;
        self.entries[slot] = None;
        Ok(())
    }

    fn purge_stream(&mut self, stream: DmaStreamId) -> Result<usize, IommuFault> {
        let mut removed = 0usize;
        for slot in &mut self.entries {
            if matches!(slot, Some(m) if m.stream() == stream) {
                *slot = None;
                removed += 1;
            }
        }
        self.stream_purges += 1;
        self.iotlb_flushes += 1;
        Ok(removed)
    }

    fn flush_iotlb(&mut self, _stream: DmaStreamId) -> Result<(), IommuFault> {
        self.iotlb_flushes += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;

    #[test]
    fn io_virtual_page_and_dma_access_enforce_alignment_and_abi_round_trip() {
        assert!(IoVirtualPage::from_aligned(0x1001).is_none());
        let iova = IoVirtualPage::from_aligned(0x0010_0000).unwrap();
        assert_eq!(iova.raw(), 0x0010_0000);
        assert!(!iova.is_null());
        assert!(IoVirtualPage::NULL.is_null());

        for access in [
            DmaAccess::DeviceReadOnly,
            DmaAccess::DeviceWriteOnly,
            DmaAccess::DeviceReadWrite,
        ] {
            assert_eq!(DmaAccess::from_abi_byte(access.to_abi_byte()), Some(access));
        }
        assert_eq!(DmaAccess::from_abi_byte(0), None);
        assert_eq!(DmaAccess::from_abi_byte(4), None);
        assert!(DmaAccess::DeviceReadOnly.allows_device_read());
        assert!(!DmaAccess::DeviceReadOnly.allows_device_write());
        assert!(!DmaAccess::DeviceWriteOnly.allows_device_read());
        assert!(DmaAccess::DeviceWriteOnly.allows_device_write());
        assert!(DmaAccess::DeviceReadWrite.allows_device_read());
        assert!(DmaAccess::DeviceReadWrite.allows_device_write());
    }

    #[test]
    fn absent_iommu_fails_fast_with_not_present() {
        let mut absent = AbsentIommu::new();
        let stream = DmaStreamId::new(0);
        let iova = IoVirtualPage::from_page_index(1);
        let frame = FrameAddress::from_frame_index(10);
        assert_eq!(
            absent.map_device(IommuMapping::new(
                stream,
                iova,
                frame,
                DmaAccess::DeviceReadWrite
            )),
            Err(IommuFault::NotPresent)
        );
        assert_eq!(
            absent.unmap_device(stream, iova),
            Err(IommuFault::NotPresent)
        );
        assert_eq!(absent.purge_stream(stream), Err(IommuFault::NotPresent));
        assert_eq!(absent.flush_iotlb(stream), Err(IommuFault::NotPresent));
    }

    #[test]
    fn safe_sealed_counted_and_traced_iommu_decorators_compose() {
        let mut fk = FakeIommu::<8>::new();
        let mut counts = IommuCounts::new();
        let mut log = FakeConsole::<1024>::new();

        let stream0 = DmaStreamId::new(0);
        let stream1 = DmaStreamId::new(1);
        let bad_stream = DmaStreamId::new(4);
        let iova0 = IoVirtualPage::from_page_index(1);
        let iova1 = IoVirtualPage::from_page_index(2);
        let iova2 = IoVirtualPage::from_page_index(3);
        let f0 = FrameAddress::from_frame_index(0x100);
        let f1 = FrameAddress::from_frame_index(0x101);
        let f2 = FrameAddress::from_frame_index(0x102);

        {
            let mut iommu = TracedIommu::new(
                CountedIommu::new(&mut counts, SafeIommu::new(4, 2, &mut fk)),
                &mut log,
            );

            // Out-of-range stream and null IOVA rejected:
            assert_eq!(
                iommu.map_device(IommuMapping::new(
                    bad_stream,
                    iova0,
                    f0,
                    DmaAccess::DeviceReadOnly
                )),
                Err(IommuFault::StreamOutOfRange)
            );
            assert_eq!(
                iommu.map_device(IommuMapping::new(
                    stream0,
                    IoVirtualPage::NULL,
                    f0,
                    DmaAccess::DeviceReadOnly
                )),
                Err(IommuFault::NullIovaForbidden)
            );

            // Map two pages up to CappedIommu ceiling = 2:
            iommu
                .map_device(IommuMapping::new(
                    stream0,
                    iova0,
                    f0,
                    DmaAccess::DeviceReadOnly,
                ))
                .unwrap();
            iommu
                .map_device(IommuMapping::new(
                    stream0,
                    iova1,
                    f1,
                    DmaAccess::DeviceWriteOnly,
                ))
                .unwrap();
            // Third mapping hits CappedIommu ceiling:
            assert_eq!(
                iommu.map_device(IommuMapping::new(
                    stream1,
                    iova2,
                    f2,
                    DmaAccess::DeviceReadWrite
                )),
                Err(IommuFault::QuotaExceeded)
            );

            // Purge stream0 frees both entries in CappedIommu and flushes IOTLB:
            assert_eq!(iommu.purge_stream(stream0), Ok(2));
            iommu.flush_iotlb(stream1).unwrap();

            // Now stream1 can map cleanly:
            iommu
                .map_device(IommuMapping::new(
                    stream1,
                    iova2,
                    f2,
                    DmaAccess::DeviceReadWrite,
                ))
                .unwrap();
        }

        // SealedIommu blocks new map_device while permitting unmap_device & purge_stream:
        let mut sealed = SealedIommu::new(&mut fk);
        assert_eq!(
            sealed.map_device(IommuMapping::new(
                stream0,
                iova0,
                f0,
                DmaAccess::DeviceReadOnly
            )),
            Err(IommuFault::Sealed)
        );
        sealed.unmap_device(stream1, iova2).unwrap();

        assert_eq!(fk.active_count(), 0);
        assert_eq!(fk.stream_purges(), 1);
        assert_eq!(fk.iotlb_flushes(), 2);
        assert_eq!(counts.mapped(), 3);
        assert_eq!(counts.purged_streams(), 1);
        assert_eq!(counts.purged_entries(), 2);
        assert_eq!(counts.flushed(), 1);
        assert_eq!(counts.faulted(), 3);
        assert!(log.text().unwrap().contains("[IOMMU] "));
    }
}
