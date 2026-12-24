//! Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Block Driver (Section 5.2), [`BlockDevice`]
//! contract, composable Elegant Objects decorators, and deterministic [`FakeBlockDevice`].

use core::fmt;
use core::sync::atomic::{fence, AtomicU8, Ordering};

use badger_dma::{CacheCoherency, DmaAddress, DmaDirection};

use crate::queue::{DescEntry, SplitVirtqueue};
use crate::transport::{MmioRegisterBus, VirtioDeviceKind, VirtioFault, VirtioMmioTransport};

/// Standard VirtIO block sector size in bytes (`512`).
pub const SECTOR_SIZE: usize = 512;

/// VirtIO Block feature: device is read-only (`VIRTIO_BLK_F_RO`, bit 5).
pub const VIRTIO_BLK_F_RO: u64 = 1 << 5;
/// VirtIO Block feature: cache flush command supported (`VIRTIO_BLK_F_FLUSH`, bit 9).
pub const VIRTIO_BLK_F_FLUSH: u64 = 1 << 9;

const VIRTIO_BLK_T_IN: u32 = 0;
const VIRTIO_BLK_T_OUT: u32 = 1;
const VIRTIO_BLK_T_FLUSH: u32 = 4;

const VIRTIO_BLK_S_OK: u8 = 0;
const VIRTIO_BLK_S_IOERR: u8 = 1;
const VIRTIO_BLK_S_UNSUPP: u8 = 2;

const DEFAULT_POLL_BUDGET: u32 = 1_000_000;
const FLUSH_POLL_MULTIPLIER: u32 = 100;

/// Immutable block I/O command encapsulating its VirtIO request type, target sector, DMA
/// direction, and poll budget without boolean flag parameters (`R14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BlockRequest<'a> {
    Read(SectorId),
    Write(SectorId, &'a [u8; SECTOR_SIZE]),
    Flush,
}

impl<'a> BlockRequest<'a> {
    const fn req_type(self) -> u32 {
        match self {
            Self::Read(_) => VIRTIO_BLK_T_IN,
            Self::Write(_, _) => VIRTIO_BLK_T_OUT,
            Self::Flush => VIRTIO_BLK_T_FLUSH,
        }
    }

    const fn sector(self) -> SectorId {
        match self {
            Self::Read(sector) | Self::Write(sector, _) => sector,
            Self::Flush => SectorId::new(0),
        }
    }

    const fn data_direction(self) -> Option<DmaDirection> {
        match self {
            Self::Read(_) => Some(DmaDirection::FromDevice),
            Self::Write(_, _) => Some(DmaDirection::ToDevice),
            Self::Flush => None,
        }
    }

    const fn write_payload(self) -> Option<&'a [u8; SECTOR_SIZE]> {
        match self {
            Self::Write(_, buf) => Some(buf),
            Self::Read(_) | Self::Flush => None,
        }
    }

    const fn poll_budget(self, base: u32) -> u32 {
        match self {
            Self::Read(_) | Self::Write(_, _) => base,
            Self::Flush => base.saturating_mul(FLUSH_POLL_MULTIPLIER),
        }
    }
}

/// Hardware-inversion contract translating driver virtual buffer pointers to DMA physical addresses.
pub trait AddressMap {
    /// Translates virtual pointer `virt` into the physical address visible to the VirtIO device.
    fn virt_to_phys(&self, virt: *const u8) -> u64;
}

impl<T: AddressMap + ?Sized> AddressMap for &T {
    fn virt_to_phys(&self, virt: *const u8) -> u64 {
        (**self).virt_to_phys(virt)
    }
}

/// Identity translator (`phys == virt`) for host tests and identity-mapped DMA arenas.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdentityMap;

impl IdentityMap {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl AddressMap for IdentityMap {
    fn virt_to_phys(&self, virt: *const u8) -> u64 {
        virt as usize as u64
    }
}

/// Linear higher-half translator (`phys = virt - va_offset`) for `TTBR1_EL1` kernel brings-up.
#[derive(Clone, Copy, Debug)]
pub struct LinearOffsetMap {
    va_offset: u64,
}

impl LinearOffsetMap {
    /// Code-free primary constructor binding `va_offset`.
    #[must_use]
    pub const fn new(va_offset: u64) -> Self {
        Self { va_offset }
    }
}

impl AddressMap for LinearOffsetMap {
    fn virt_to_phys(&self, virt: *const u8) -> u64 {
        (virt as usize as u64).wrapping_sub(self.va_offset)
    }
}

/// Strongly typed 512-byte Logical Block Address (LBA).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SectorId(u64);

impl SectorId {
    /// Primary constructor.
    #[must_use]
    pub const fn new(lba: u64) -> Self {
        Self(lba)
    }

    /// Raw 64-bit sector index.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Checked offset addition.
    #[must_use]
    pub const fn checked_add(self, offset: u64) -> Option<Self> {
        match self.0.checked_add(offset) {
            Some(v) => Some(Self(v)),
            None => None,
        }
    }
}

/// Typed failure raised by [`BlockDevice`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockFault {
    /// Sector index is outside `[0 .. sector_count)`.
    OutOfBounds { sector: SectorId, limit: u64 },
    /// Write or flush attempted on a read-only block device.
    ReadOnly,
    /// Underlying VirtIO transport or queue error.
    Transport(VirtioFault),
    /// VirtIO block device reported `VIRTIO_BLK_S_IOERR`.
    DeviceIoError,
    /// VirtIO block device reported `VIRTIO_BLK_S_UNSUPP`.
    UnsupportedCommand,
    /// VirtIO block device returned an unrecognized status byte.
    UnknownStatus(u8),
}

impl fmt::Display for BlockFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { sector, limit } => {
                write!(f, "sector {} out of bounds (limit {limit})", sector.raw())
            }
            Self::ReadOnly => f.write_str("block device is read-only"),
            Self::Transport(err) => write!(f, "virtio-blk transport fault: {err}"),
            Self::DeviceIoError => f.write_str("virtio-blk device reported I/O error"),
            Self::UnsupportedCommand => f.write_str("virtio-blk command unsupported"),
            Self::UnknownStatus(s) => write!(f, "virtio-blk unknown status byte {s:#04x}"),
        }
    }
}

/// Minimal 4-method hardware-blind contract for 512-byte sector storage devices.
///
/// Designed to be directly consumed by `badger-store` (Phase 4 storage core) as well as
/// isolated EL0 VirtIO block drivers and host simulators.
pub trait BlockDevice {
    /// Total number of addressable 512-byte sectors.
    fn sector_count(&self) -> u64;

    /// Reads 512 bytes from `sector` into `buf`.
    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault>;

    /// Writes 512 bytes from `buf` into `sector`.
    fn write_sector(&mut self, sector: SectorId, buf: &[u8; SECTOR_SIZE])
        -> Result<(), BlockFault>;

    /// Flushes volatile device write caches to persistent storage.
    fn flush(&mut self) -> Result<(), BlockFault>;
}

/// VirtIO 1.2 block request header (`struct virtio_blk_req`, 16 bytes), cache-line isolated.
#[repr(C, align(64))]
struct AlignedBlkHeader {
    req_type: u32,
    reserved: u32,
    sector: u64,
}

impl AlignedBlkHeader {
    const fn new() -> Self {
        Self {
            req_type: 0,
            reserved: 0,
            sector: 0,
        }
    }
}

/// Cache-line aligned 512-byte DMA sector bounce buffer preventing false sharing.
#[repr(C, align(64))]
struct AlignedSector {
    bytes: [u8; SECTOR_SIZE],
}

impl AlignedSector {
    const fn new() -> Self {
        Self {
            bytes: [0; SECTOR_SIZE],
        }
    }
}

/// Cache-line aligned 1-byte VirtIO block status slot using `AtomicU8` for volatile-safe reads.
#[repr(C, align(64))]
struct AlignedBlkStatus {
    byte: AtomicU8,
}

impl AlignedBlkStatus {
    const fn new() -> Self {
        Self {
            byte: AtomicU8::new(0xff),
        }
    }
}

/// Pinned DMA backing memory for [`VirtioBlock`].
///
/// Keeping DMA rings and bounce buffers in a separate caller-owned struct borrowed by
/// [`VirtioBlock`] guarantees physical addresses registered with VirtIO hardware
/// never shift if the driver handle itself is moved.
#[repr(C, align(4096))]
pub struct VirtioBlkMemory {
    queue: SplitVirtqueue<8>,
    header: AlignedBlkHeader,
    sector: AlignedSector,
    status: AlignedBlkStatus,
}

impl VirtioBlkMemory {
    /// Code-free primary constructor initializing zeroed DMA rings and bounce buffers.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            queue: SplitVirtqueue::new(),
            header: AlignedBlkHeader::new(),
            sector: AlignedSector::new(),
            status: AlignedBlkStatus::new(),
        }
    }
}

impl Default for VirtioBlkMemory {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Block Driver implementing [`BlockDevice`].
pub struct VirtioBlock<'a, B, C, T> {
    transport: VirtioMmioTransport<B>,
    memory: &'a mut VirtioBlkMemory,
    cache: C,
    translator: T,
    sectors: u64,
    read_only: bool,
    supports_flush: bool,
    poll_budget: u32,
}

impl<'a, B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> VirtioBlock<'a, B, C, T> {
    /// Probes, negotiates VirtIO 1.2 block features, configures Queue 0, and activates the device.
    pub fn initialize(
        mut transport: VirtioMmioTransport<B>,
        memory: &'a mut VirtioBlkMemory,
        cache: C,
        translator: T,
    ) -> Result<Self, VirtioFault> {
        let negotiated = transport.negotiate_features(
            VirtioDeviceKind::Block,
            VIRTIO_BLK_F_RO | VIRTIO_BLK_F_FLUSH,
        )?;
        let sectors = transport.read_config_u64(0);
        let addrs = memory
            .queue
            .queue_addresses(|ptr| translator.virt_to_phys(ptr));
        transport.configure_queue(0, memory.queue.capacity(), addrs)?;
        transport.finish_init();

        Ok(Self {
            transport,
            memory,
            cache,
            translator,
            sectors,
            read_only: (negotiated & VIRTIO_BLK_F_RO) != 0,
            supports_flush: (negotiated & VIRTIO_BLK_F_FLUSH) != 0,
            poll_budget: DEFAULT_POLL_BUDGET,
        })
    }

    /// Returns `true` if the device advertised `VIRTIO_BLK_F_RO`.
    #[must_use]
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Returns `true` if the device advertised `VIRTIO_BLK_F_FLUSH`.
    #[must_use]
    pub const fn supports_flush(&self) -> bool {
        self.supports_flush
    }

    /// Borrows the underlying [`VirtioMmioTransport`].
    #[must_use]
    pub const fn transport(&self) -> &VirtioMmioTransport<B> {
        &self.transport
    }

    #[cfg(test)]
    const fn with_poll_budget(mut self, poll_budget: u32) -> Self {
        self.poll_budget = poll_budget;
        self
    }

    fn execute_io(&mut self, request: BlockRequest<'_>) -> Result<(), BlockFault> {
        // Never mutate DMA bounce buffers or submit overlapping chains while a previously
        // timed-out request is still owned by the device (`G2`, prevents stale completions).
        if self.memory.queue.in_flight_descriptors() > 0 {
            if self.memory.queue.pop_used().is_some() {
                let _ = self.transport.acknowledge_interrupt();
                fence(Ordering::SeqCst);
            }
            if self.memory.queue.in_flight_descriptors() > 0 {
                return Err(BlockFault::Transport(VirtioFault::DeviceTimeout));
            }
        }

        if let Some(payload) = request.write_payload() {
            self.memory.sector.bytes.copy_from_slice(payload);
        }
        self.memory.header.req_type = request.req_type();
        self.memory.header.reserved = 0;
        self.memory.header.sector = request.sector().raw();
        self.memory.status.byte.store(0xff, Ordering::Release);

        let hdr_phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.header) as *const u8);
        let data_phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.sector.bytes) as *const u8);
        let status_phys = self
            .translator
            .virt_to_phys(core::ptr::addr_of!(self.memory.status) as *const u8);

        self.cache
            .prepare(DmaAddress::new(hdr_phys), 16, DmaDirection::ToDevice)
            .map_err(|e| BlockFault::Transport(VirtioFault::Cache(e)))?;
        if let Some(dir) = request.data_direction() {
            self.cache
                .prepare(DmaAddress::new(data_phys), SECTOR_SIZE, dir)
                .map_err(|e| BlockFault::Transport(VirtioFault::Cache(e)))?;
        }
        self.cache
            .prepare(DmaAddress::new(status_phys), 1, DmaDirection::FromDevice)
            .map_err(|e| BlockFault::Transport(VirtioFault::Cache(e)))?;

        let push_result = match request.data_direction() {
            Some(DmaDirection::FromDevice) => self.memory.queue.push_chain(&[
                DescEntry::device_read(hdr_phys, 16),
                DescEntry::device_write(data_phys, SECTOR_SIZE as u32),
                DescEntry::device_write(status_phys, 1),
            ]),
            Some(DmaDirection::ToDevice) => self.memory.queue.push_chain(&[
                DescEntry::device_read(hdr_phys, 16),
                DescEntry::device_read(data_phys, SECTOR_SIZE as u32),
                DescEntry::device_write(status_phys, 1),
            ]),
            Some(DmaDirection::Bidirectional) => self.memory.queue.push_chain(&[
                DescEntry::device_read(hdr_phys, 16),
                DescEntry::device_write(data_phys, SECTOR_SIZE as u32),
                DescEntry::device_write(status_phys, 1),
            ]),
            None => self.memory.queue.push_chain(&[
                DescEntry::device_read(hdr_phys, 16),
                DescEntry::device_write(status_phys, 1),
            ]),
        };

        push_result.map_err(|e| BlockFault::Transport(VirtioFault::Queue(e)))?;
        self.transport.notify_queue(0);

        let budget = request.poll_budget(self.poll_budget);
        let mut spins = 0_u32;
        while self.memory.queue.pop_used().is_none() {
            spins += 1;
            if spins >= budget {
                return Err(BlockFault::Transport(VirtioFault::DeviceTimeout));
            }
            core::hint::spin_loop();
        }
        let _ = self.transport.acknowledge_interrupt();
        fence(Ordering::SeqCst);

        if request.data_direction() == Some(DmaDirection::FromDevice) {
            self.cache
                .finish(
                    DmaAddress::new(data_phys),
                    SECTOR_SIZE,
                    DmaDirection::FromDevice,
                )
                .map_err(|e| BlockFault::Transport(VirtioFault::Cache(e)))?;
        }
        self.cache
            .finish(DmaAddress::new(status_phys), 1, DmaDirection::FromDevice)
            .map_err(|e| BlockFault::Transport(VirtioFault::Cache(e)))?;

        match self.memory.status.byte.load(Ordering::Acquire) {
            VIRTIO_BLK_S_OK => Ok(()),
            VIRTIO_BLK_S_IOERR => Err(BlockFault::DeviceIoError),
            VIRTIO_BLK_S_UNSUPP => Err(BlockFault::UnsupportedCommand),
            other => Err(BlockFault::UnknownStatus(other)),
        }
    }
}

impl<B: MmioRegisterBus, C: CacheCoherency, T: AddressMap> BlockDevice
    for VirtioBlock<'_, B, C, T>
{
    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        if sector.raw() >= self.sectors {
            return Err(BlockFault::OutOfBounds {
                sector,
                limit: self.sectors,
            });
        }
        self.execute_io(BlockRequest::Read(sector))?;
        buf.copy_from_slice(&self.memory.sector.bytes);
        Ok(())
    }

    fn write_sector(
        &mut self,
        sector: SectorId,
        buf: &[u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        if self.read_only {
            return Err(BlockFault::ReadOnly);
        }
        if sector.raw() >= self.sectors {
            return Err(BlockFault::OutOfBounds {
                sector,
                limit: self.sectors,
            });
        }
        self.execute_io(BlockRequest::Write(sector, buf))
    }

    fn flush(&mut self) -> Result<(), BlockFault> {
        if !self.supports_flush {
            return Ok(());
        }
        self.execute_io(BlockRequest::Flush)
    }
}

/// Composable [`BlockDevice`] decorator enforcing immutable read-only access (e.g. `bundle/`).
pub struct ReadOnlyBlock<D> {
    origin: D,
}

impl<D> ReadOnlyBlock<D> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self { origin }
    }
}

impl<D: BlockDevice> BlockDevice for ReadOnlyBlock<D> {
    fn sector_count(&self) -> u64 {
        self.origin.sector_count()
    }

    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        self.origin.read_sector(sector, buf)
    }

    fn write_sector(
        &mut self,
        _sector: SectorId,
        _buf: &[u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        Err(BlockFault::ReadOnly)
    }

    fn flush(&mut self) -> Result<(), BlockFault> {
        Err(BlockFault::ReadOnly)
    }
}

/// Composable [`BlockDevice`] decorator confining access to a partition window
/// `[base_sector .. base_sector + length)` with zero ambient disk reachability.
pub struct BoundedBlock<D> {
    origin: D,
    base_sector: u64,
    length: u64,
}

impl<D> BoundedBlock<D> {
    /// Code-free primary constructor confining `origin` to `[base_sector .. base_sector + length)`.
    #[must_use]
    pub const fn new(origin: D, base_sector: u64, length: u64) -> Self {
        Self {
            origin,
            base_sector,
            length,
        }
    }

    fn translate(&self, sector: SectorId) -> Result<SectorId, BlockFault> {
        if sector.raw() >= self.length {
            return Err(BlockFault::OutOfBounds {
                sector,
                limit: self.length,
            });
        }
        sector
            .checked_add(self.base_sector)
            .ok_or(BlockFault::OutOfBounds {
                sector,
                limit: self.length,
            })
    }
}

impl<D: BlockDevice> BlockDevice for BoundedBlock<D> {
    fn sector_count(&self) -> u64 {
        let underlying = self.origin.sector_count();
        let avail = underlying.saturating_sub(self.base_sector);
        if self.length < avail {
            self.length
        } else {
            avail
        }
    }

    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        let phys = self.translate(sector)?;
        self.origin.read_sector(phys, buf)
    }

    fn write_sector(
        &mut self,
        sector: SectorId,
        buf: &[u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        let phys = self.translate(sector)?;
        self.origin.write_sector(phys, buf)
    }

    fn flush(&mut self) -> Result<(), BlockFault> {
        self.origin.flush()
    }
}

/// Composable [`BlockDevice`] decorator counting reads, writes, flushes, and errors.
pub struct CountedBlock<D> {
    origin: D,
    reads: u64,
    writes: u64,
    flushes: u64,
    errors: u64,
}

impl<D> CountedBlock<D> {
    /// Code-free primary constructor wrapping `origin`.
    #[must_use]
    pub const fn new(origin: D) -> Self {
        Self {
            origin,
            reads: 0,
            writes: 0,
            flushes: 0,
            errors: 0,
        }
    }

    /// Total successful sector reads.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Total successful sector writes.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Total successful flushes.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Total failed block operations.
    #[must_use]
    pub const fn errors(&self) -> u64 {
        self.errors
    }
}

impl<D: BlockDevice> BlockDevice for CountedBlock<D> {
    fn sector_count(&self) -> u64 {
        self.origin.sector_count()
    }

    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        match self.origin.read_sector(sector, buf) {
            Ok(()) => {
                self.reads = self.reads.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }

    fn write_sector(
        &mut self,
        sector: SectorId,
        buf: &[u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        match self.origin.write_sector(sector, buf) {
            Ok(()) => {
                self.writes = self.writes.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }

    fn flush(&mut self) -> Result<(), BlockFault> {
        match self.origin.flush() {
            Ok(()) => {
                self.flushes = self.flushes.saturating_add(1);
                Ok(())
            }
            Err(err) => {
                self.errors = self.errors.saturating_add(1);
                Err(err)
            }
        }
    }
}

/// Deterministic in-memory [`BlockDevice`] fake with fixed `SECTORS` capacity for host tests and
/// `adapter-linux-sim`.
pub struct FakeBlockDevice<const SECTORS: usize> {
    storage: [[u8; SECTOR_SIZE]; SECTORS],
    flushes: u64,
}

impl<const SECTORS: usize> FakeBlockDevice<SECTORS> {
    /// Code-free primary constructor allocating `SECTORS` zeroed 512-byte sectors.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            storage: [[0; SECTOR_SIZE]; SECTORS],
            flushes: 0,
        }
    }

    /// Total flush requests observed by this fake device.
    #[must_use]
    pub const fn flush_count(&self) -> u64 {
        self.flushes
    }
}

impl<const SECTORS: usize> Default for FakeBlockDevice<SECTORS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const SECTORS: usize> BlockDevice for FakeBlockDevice<SECTORS> {
    fn sector_count(&self) -> u64 {
        SECTORS as u64
    }

    fn read_sector(
        &mut self,
        sector: SectorId,
        buf: &mut [u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        let idx = usize::try_from(sector.raw()).map_err(|_| BlockFault::OutOfBounds {
            sector,
            limit: SECTORS as u64,
        })?;
        if idx >= SECTORS {
            return Err(BlockFault::OutOfBounds {
                sector,
                limit: SECTORS as u64,
            });
        }
        buf.copy_from_slice(&self.storage[idx]);
        Ok(())
    }

    fn write_sector(
        &mut self,
        sector: SectorId,
        buf: &[u8; SECTOR_SIZE],
    ) -> Result<(), BlockFault> {
        let idx = usize::try_from(sector.raw()).map_err(|_| BlockFault::OutOfBounds {
            sector,
            limit: SECTORS as u64,
        })?;
        if idx >= SECTORS {
            return Err(BlockFault::OutOfBounds {
                sector,
                limit: SECTORS as u64,
            });
        }
        self.storage[idx].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), BlockFault> {
        self.flushes = self.flushes.saturating_add(1);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_block_bounded_readonly_and_counted_decorators_compose() {
        let mut raw = FakeBlockDevice::<16>::new();
        let mut pattern = [0_u8; SECTOR_SIZE];
        pattern[..8].copy_from_slice(b"BADGEROS");
        raw.write_sector(SectorId::new(4), &pattern).unwrap();

        let mut slice = CountedBlock::new(BoundedBlock::new(raw, 4, 4));
        assert_eq!(slice.sector_count(), 4);

        let mut read_back = [0_u8; SECTOR_SIZE];
        slice.read_sector(SectorId::new(0), &mut read_back).unwrap();
        assert_eq!(&read_back[..8], b"BADGEROS");

        assert_eq!(
            slice.read_sector(SectorId::new(4), &mut read_back),
            Err(BlockFault::OutOfBounds {
                sector: SectorId::new(4),
                limit: 4
            })
        );
        assert_eq!(slice.reads(), 1);
        assert_eq!(slice.errors(), 1);

        let mut ro = ReadOnlyBlock::new(slice);
        assert_eq!(
            ro.write_sector(SectorId::new(0), &pattern),
            Err(BlockFault::ReadOnly)
        );
        assert_eq!(ro.flush(), Err(BlockFault::ReadOnly));
    }

    #[test]
    fn virtio_block_refuses_overlap_after_timeout_and_reclaims_late_completion() {
        use badger_dma::CoherentCache;

        use crate::transport::FakeVirtioBus;

        let mut bus = FakeVirtioBus::new(VirtioDeviceKind::Block, VIRTIO_BLK_F_FLUSH);
        bus.set_config_u64(0, 16);
        let mut mem = VirtioBlkMemory::new();
        let mut blk = VirtioBlock::initialize(
            VirtioMmioTransport::new(bus),
            &mut mem,
            CoherentCache::new(),
            IdentityMap::new(),
        )
        .expect("init virtio block")
        .with_poll_budget(4);

        assert_eq!(
            BlockRequest::Flush.poll_budget(DEFAULT_POLL_BUDGET),
            DEFAULT_POLL_BUDGET * FLUSH_POLL_MULTIPLIER
        );

        // First flush times out with 2 descriptors still owned by the device.
        assert_eq!(
            blk.flush(),
            Err(BlockFault::Transport(VirtioFault::DeviceTimeout))
        );
        assert_eq!(blk.transport().bus().notify_count(), 1);
        assert_eq!(blk.memory.queue.in_flight_descriptors(), 2);

        // Overlapping write must fail immediately without touching DMA sector buffer or ringing
        // the queue doorbell again.
        let payload = [0xA5_u8; SECTOR_SIZE];
        assert_eq!(
            blk.write_sector(SectorId::new(1), &payload),
            Err(BlockFault::Transport(VirtioFault::DeviceTimeout))
        );
        assert_eq!(blk.transport().bus().notify_count(), 1);
        assert_eq!(blk.memory.sector.bytes, [0_u8; SECTOR_SIZE]);

        // Device finishes the late flush; next call reclaims the stale completion BEFORE
        // submitting its own request (never mistaking the late completion for its own).
        blk.memory
            .status
            .byte
            .store(VIRTIO_BLK_S_OK, Ordering::Release);
        blk.memory.queue.complete_simulated(0, 1);

        assert_eq!(
            blk.write_sector(SectorId::new(1), &payload),
            Err(BlockFault::Transport(VirtioFault::DeviceTimeout))
        );
        assert_eq!(blk.transport().bus().notify_count(), 2);
        assert_eq!(blk.memory.sector.bytes, payload);
        assert_eq!(blk.memory.queue.in_flight_descriptors(), 3);
    }
}
