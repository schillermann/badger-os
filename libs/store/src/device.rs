//! Hardware-blind [`BlockDevice`] contract, composable Elegant Objects decorators
//! ([`CountedDevice`], [`ReadOnlyDevice`], [`CrashInjectedDevice`]), and deterministic
//! [`FakeRamDisk`] fake.

use core::fmt;

/// Fixed block size in bytes (`512`), matching VirtIO-Blk sectors and SD/MMC blocks.
pub const BLOCK_SIZE: usize = 512;

/// Strongly typed 0-based logical block index on a [`BlockDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(u64);

impl BlockId {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(index: u64) -> Self {
        Self(index)
    }

    /// Raw 64-bit block index.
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

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "block#{}", self.0)
    }
}

/// Typed failure raised by a [`BlockDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceFault {
    /// Block index is outside `[0 .. block_count)`.
    OutOfBounds { block: BlockId, limit: u64 },
    /// Write or flush attempted on a read-only device.
    ReadOnly,
    /// Simulated or real sudden power loss aborted the operation.
    PowerLoss,
    /// Underlying hardware I/O error.
    IoError,
    /// Block device did not complete I/O within its wait budget.
    Timeout,
    /// Volatile write-back cache capacity exceeded before flush.
    CacheFull,
}

impl fmt::Display for DeviceFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { block, limit } => {
                write!(f, "{block} out of bounds (limit {limit})")
            }
            Self::ReadOnly => write!(f, "block device is read-only"),
            Self::PowerLoss => write!(f, "power loss interrupted block I/O"),
            Self::IoError => write!(f, "block device I/O error"),
            Self::Timeout => write!(f, "block device I/O timed out"),
            Self::CacheFull => write!(f, "volatile write-back cache exhausted before flush"),
        }
    }
}

/// Minimal hardware-blind block storage contract consumed by `badger-store`.
pub trait BlockDevice {
    /// Total number of addressable [`BLOCK_SIZE`]-byte blocks.
    fn block_count(&self) -> u64;

    /// Reads block `id` into `buf`.
    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault>;

    /// Writes `buf` to block `id`.
    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault>;

    /// Forces all prior writes to durable storage.
    fn flush(&mut self) -> Result<(), DeviceFault>;
}

impl<D: BlockDevice + ?Sized> BlockDevice for &mut D {
    fn block_count(&self) -> u64 {
        (**self).block_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        (**self).read_block(id, buf)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        (**self).write_block(id, buf)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        (**self).flush()
    }
}

/// Deterministic zero-heap in-memory [`BlockDevice`] fake with `N` blocks.
#[derive(Clone)]
pub struct FakeRamDisk<const N: usize> {
    blocks: [[u8; BLOCK_SIZE]; N],
    flushes: u64,
}

impl<const N: usize> FakeRamDisk<N> {
    /// Code-free primary constructor initializing all `N` blocks to zero.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            blocks: [[0u8; BLOCK_SIZE]; N],
            flushes: 0,
        }
    }

    /// Number of durable `flush` calls completed.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Directly flips a single byte on the medium to simulate silent bitrot / corruption.
    pub fn corrupt_byte(&mut self, id: BlockId, offset: usize) -> Result<(), DeviceFault> {
        let idx = usize::try_from(id.raw()).map_err(|_| DeviceFault::OutOfBounds {
            block: id,
            limit: N as u64,
        })?;
        if idx >= N || offset >= BLOCK_SIZE {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: N as u64,
            });
        }
        self.blocks[idx][offset] ^= 0xff;
        Ok(())
    }

    /// Writes only the first `prefix_len` bytes of `buf` into `id`, simulating a torn sector write.
    pub fn write_torn(
        &mut self,
        id: BlockId,
        buf: &[u8; BLOCK_SIZE],
        prefix_len: usize,
    ) -> Result<(), DeviceFault> {
        let idx = usize::try_from(id.raw()).map_err(|_| DeviceFault::OutOfBounds {
            block: id,
            limit: N as u64,
        })?;
        if idx >= N {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: N as u64,
            });
        }
        let len = prefix_len.min(BLOCK_SIZE);
        self.blocks[idx][..len].copy_from_slice(&buf[..len]);
        Ok(())
    }
}

impl<const N: usize> Default for FakeRamDisk<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BlockDevice for FakeRamDisk<N> {
    fn block_count(&self) -> u64 {
        N as u64
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        let idx = usize::try_from(id.raw()).map_err(|_| DeviceFault::OutOfBounds {
            block: id,
            limit: N as u64,
        })?;
        if idx >= N {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: N as u64,
            });
        }
        buf.copy_from_slice(&self.blocks[idx]);
        Ok(())
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        let idx = usize::try_from(id.raw()).map_err(|_| DeviceFault::OutOfBounds {
            block: id,
            limit: N as u64,
        })?;
        if idx >= N {
            return Err(DeviceFault::OutOfBounds {
                block: id,
                limit: N as u64,
            });
        }
        self.blocks[idx].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.flushes = self.flushes.saturating_add(1);
        Ok(())
    }
}

/// Composable decorator rejecting all write and flush operations.
pub struct ReadOnlyDevice<D> {
    inner: D,
}

impl<D> ReadOnlyDevice<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: D) -> Self {
        Self { inner }
    }

    /// Consumes the decorator and returns the wrapped device.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.inner
    }
}

impl<D: BlockDevice> BlockDevice for ReadOnlyDevice<D> {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.inner.read_block(id, buf)
    }

    fn write_block(&mut self, _id: BlockId, _buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        Err(DeviceFault::ReadOnly)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        Err(DeviceFault::ReadOnly)
    }
}

/// Composable telemetry decorator counting reads, writes, superblock flips, and flushes.
///
/// Proves flash-wear friendliness (sequential writes, single superblock flip per group commit).
pub struct CountedDevice<D> {
    inner: D,
    reads: u64,
    writes: u64,
    superblock_writes: u64,
    flushes: u64,
}

impl<D> CountedDevice<D> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: D) -> Self {
        Self {
            inner,
            reads: 0,
            writes: 0,
            superblock_writes: 0,
            flushes: 0,
        }
    }

    /// Total `read_block` invocations.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Total `write_block` invocations.
    #[must_use]
    pub const fn writes(&self) -> u64 {
        self.writes
    }

    /// Total `write_block` invocations targeting superblock slots (`BlockId(0)` or `BlockId(1)`).
    #[must_use]
    pub const fn superblock_writes(&self) -> u64 {
        self.superblock_writes
    }

    /// Total `flush` invocations.
    #[must_use]
    pub const fn flushes(&self) -> u64 {
        self.flushes
    }

    /// Resets all counters to zero without touching the wrapped device.
    pub fn reset_counters(&mut self) {
        self.reads = 0;
        self.writes = 0;
        self.superblock_writes = 0;
        self.flushes = 0;
    }

    /// Borrows the wrapped device immutably.
    #[must_use]
    pub const fn inner(&self) -> &D {
        &self.inner
    }

    /// Borrows the wrapped device mutably.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut D {
        &mut self.inner
    }

    /// Consumes the decorator and returns the wrapped device.
    #[must_use]
    pub fn into_inner(self) -> D {
        self.inner
    }
}

impl<D: BlockDevice> BlockDevice for CountedDevice<D> {
    fn block_count(&self) -> u64 {
        self.inner.block_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.reads = self.reads.saturating_add(1);
        self.inner.read_block(id, buf)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        self.writes = self.writes.saturating_add(1);
        if id.raw() < 2 {
            self.superblock_writes = self.superblock_writes.saturating_add(1);
        }
        self.inner.write_block(id, buf)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        self.flushes = self.flushes.saturating_add(1);
        self.inner.flush()
    }
}

/// Fault-injection policy for [`CrashInjectedDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashPolicy {
    /// No fault injection; writes still stage in the volatile cache until `flush()`.
    Healthy,
    /// Cut power on the `n`-th write (1-indexed), optionally leaving a torn prefix of `torn_bytes`
    /// persisted on the durable medium before returning [`DeviceFault::PowerLoss`].
    FailOnWrite {
        write_number: u64,
        torn_bytes: usize,
    },
    /// Cut power on the `n`-th `flush()` call (1-indexed), dropping all unflushed cache blocks.
    FailOnFlush { flush_number: u64 },
}

#[derive(Clone, Copy)]
struct CachedBlock {
    occupied: bool,
    id: BlockId,
    data: [u8; BLOCK_SIZE],
}

impl CachedBlock {
    const EMPTY: Self = Self {
        occupied: false,
        id: BlockId::new(0),
        data: [0u8; BLOCK_SIZE],
    };
}

/// Crash-injection decorator simulating a volatile disk write-back cache, torn sector writes,
/// and sudden power loss.
///
/// Writes stay in the volatile cache until `flush()` persists them to `durable`. Calling
/// [`Self::power_cycle`] discards all unflushed volatile writes and restores power so recovery
/// can be tested deterministically against the durable medium.
pub struct CrashInjectedDevice<D, const CACHE: usize> {
    durable: D,
    cache: [CachedBlock; CACHE],
    policy: CrashPolicy,
    writes_seen: u64,
    flushes_seen: u64,
    power_lost: bool,
}

impl<D, const CACHE: usize> CrashInjectedDevice<D, CACHE> {
    /// Primary constructor wrapping a durable [`BlockDevice`] with a [`CrashPolicy`].
    #[must_use]
    pub const fn new(durable: D, policy: CrashPolicy) -> Self {
        Self {
            durable,
            cache: [CachedBlock::EMPTY; CACHE],
            policy,
            writes_seen: 0,
            flushes_seen: 0,
            power_lost: false,
        }
    }

    /// Updates the active crash policy and resets fault counters.
    pub fn arm(&mut self, policy: CrashPolicy) {
        self.policy = policy;
        self.writes_seen = 0;
        self.flushes_seen = 0;
        self.power_lost = false;
    }

    /// Returns `true` if a simulated power loss has occurred since the last `power_cycle`.
    #[must_use]
    pub const fn power_lost(&self) -> bool {
        self.power_lost
    }

    /// Simulates power restoration after an abrupt power cut: drops all unflushed volatile writes
    /// and clears the fault state with [`CrashPolicy::Healthy`].
    pub fn power_cycle(&mut self) {
        for slot in &mut self.cache {
            slot.occupied = false;
        }
        self.power_lost = false;
        self.writes_seen = 0;
        self.flushes_seen = 0;
        self.policy = CrashPolicy::Healthy;
    }

    /// Borrows the durable underlying device immutably.
    #[must_use]
    pub const fn durable(&self) -> &D {
        &self.durable
    }

    /// Borrows the durable underlying device mutably.
    #[must_use]
    pub fn durable_mut(&mut self) -> &mut D {
        &mut self.durable
    }

    /// Consumes the decorator and returns the durable underlying device.
    #[must_use]
    pub fn into_durable(self) -> D {
        self.durable
    }
}

impl<D: BlockDevice, const CACHE: usize> BlockDevice for CrashInjectedDevice<D, CACHE> {
    fn block_count(&self) -> u64 {
        self.durable.block_count()
    }

    fn read_block(&mut self, id: BlockId, buf: &mut [u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if self.power_lost {
            return Err(DeviceFault::PowerLoss);
        }
        for slot in &self.cache {
            if slot.occupied && slot.id == id {
                buf.copy_from_slice(&slot.data);
                return Ok(());
            }
        }
        self.durable.read_block(id, buf)
    }

    fn write_block(&mut self, id: BlockId, buf: &[u8; BLOCK_SIZE]) -> Result<(), DeviceFault> {
        if self.power_lost {
            return Err(DeviceFault::PowerLoss);
        }
        let limit = self.durable.block_count();
        if id.raw() >= limit {
            return Err(DeviceFault::OutOfBounds { block: id, limit });
        }

        self.writes_seen = self.writes_seen.saturating_add(1);
        if let CrashPolicy::FailOnWrite {
            write_number,
            torn_bytes,
        } = self.policy
        {
            if self.writes_seen == write_number {
                if torn_bytes > 0 {
                    let mut existing = [0u8; BLOCK_SIZE];
                    self.durable.read_block(id, &mut existing)?;
                    let prefix = torn_bytes.min(BLOCK_SIZE);
                    existing[..prefix].copy_from_slice(&buf[..prefix]);
                    self.durable.write_block(id, &existing)?;
                    self.durable.flush()?;
                }
                self.power_lost = true;
                return Err(DeviceFault::PowerLoss);
            }
        }

        // Update existing cached entry or insert into a free slot
        for slot in &mut self.cache {
            if slot.occupied && slot.id == id {
                slot.data.copy_from_slice(buf);
                return Ok(());
            }
        }
        for slot in &mut self.cache {
            if !slot.occupied {
                slot.occupied = true;
                slot.id = id;
                slot.data.copy_from_slice(buf);
                return Ok(());
            }
        }
        Err(DeviceFault::CacheFull)
    }

    fn flush(&mut self) -> Result<(), DeviceFault> {
        if self.power_lost {
            return Err(DeviceFault::PowerLoss);
        }
        self.flushes_seen = self.flushes_seen.saturating_add(1);
        if let CrashPolicy::FailOnFlush { flush_number } = self.policy {
            if self.flushes_seen == flush_number {
                self.power_lost = true;
                return Err(DeviceFault::PowerLoss);
            }
        }
        for slot in &mut self.cache {
            if slot.occupied {
                self.durable.write_block(slot.id, &slot.data)?;
                slot.occupied = false;
            }
        }
        self.durable.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fk_ram_disk_and_decorators_enforce_bounds_readonly_and_counts() {
        let mut dev = CountedDevice::new(FakeRamDisk::<4>::new());
        let data = [0x5au8; BLOCK_SIZE];
        dev.write_block(BlockId::new(0), &data).unwrap();
        dev.write_block(BlockId::new(2), &data).unwrap();
        dev.flush().unwrap();

        let mut out = [0u8; BLOCK_SIZE];
        dev.read_block(BlockId::new(2), &mut out).unwrap();
        assert_eq!(out, data);
        assert_eq!(dev.reads(), 1);
        assert_eq!(dev.writes(), 2);
        assert_eq!(dev.superblock_writes(), 1);
        assert_eq!(dev.flushes(), 1);

        assert_eq!(
            dev.read_block(BlockId::new(4), &mut out),
            Err(DeviceFault::OutOfBounds {
                block: BlockId::new(4),
                limit: 4,
            })
        );

        let mut ro = ReadOnlyDevice::new(dev.into_inner());
        assert_eq!(
            ro.write_block(BlockId::new(0), &data),
            Err(DeviceFault::ReadOnly)
        );
        assert_eq!(ro.flush(), Err(DeviceFault::ReadOnly));
    }

    #[test]
    fn crash_injecting_device_drops_unflushed_writes_and_persists_torn_prefix() {
        let mut disk =
            CrashInjectedDevice::<_, 8>::new(FakeRamDisk::<4>::new(), CrashPolicy::Healthy);
        let original = [0x11u8; BLOCK_SIZE];
        disk.write_block(BlockId::new(0), &original).unwrap();
        disk.flush().unwrap();

        // Write without flush -> power cycle drops it
        let unflushed = [0x22u8; BLOCK_SIZE];
        disk.write_block(BlockId::new(0), &unflushed).unwrap();
        disk.power_cycle();
        let mut read_back = [0u8; BLOCK_SIZE];
        disk.read_block(BlockId::new(0), &mut read_back).unwrap();
        assert_eq!(read_back, original);

        // Torn write on write #1 leaves first 64 bytes new and rest old
        disk.arm(CrashPolicy::FailOnWrite {
            write_number: 1,
            torn_bytes: 64,
        });
        assert_eq!(
            disk.write_block(BlockId::new(0), &unflushed),
            Err(DeviceFault::PowerLoss)
        );
        assert!(disk.power_lost());
        disk.power_cycle();
        disk.read_block(BlockId::new(0), &mut read_back).unwrap();
        assert_eq!(&read_back[..64], &[0x22u8; 64]);
        assert_eq!(&read_back[64..], &[0x11u8; BLOCK_SIZE - 64]);
    }
}
