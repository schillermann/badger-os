//! Checksummed A/B root-pointer superblock pair at fixed offsets (`BlockId(0)` and `BlockId(1)`),
//! circular [`LogCursor`], and `pending` / `confirmed` [`SystemRoots`] boot lifecycle.

use core::fmt;

use crate::device::{BlockDevice, BlockId, DeviceFault, BLOCK_SIZE};
use crate::hash::{ContentHash, HASH_LEN};

/// Fixed block offset of Superblock Slot A.
pub const SUPERBLOCK_A_BLOCK: BlockId = BlockId::new(0);
/// Fixed block offset of Superblock Slot B.
pub const SUPERBLOCK_B_BLOCK: BlockId = BlockId::new(1);
/// First block of the append-only log area.
pub const LOG_START_BLOCK: BlockId = BlockId::new(2);

/// Minimum free-space reserve in blocks so root drops and GC can always make progress.
pub const MIN_RESERVE_BLOCKS: u32 = 2;

const SUPERBLOCK_MAGIC: [u8; 8] = *b"BDGRSTOR";
const SUPERBLOCK_VERSION: u16 = 1;
const CHECKSUM_OFFSET: usize = BLOCK_SIZE - HASH_LEN;

/// Which slot of the A/B superblock pair holds a given generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperblockSlot {
    /// Slot A at [`SUPERBLOCK_A_BLOCK`].
    A,
    /// Slot B at [`SUPERBLOCK_B_BLOCK`].
    B,
}

impl SuperblockSlot {
    /// Returns the fixed [`BlockId`] of this superblock slot.
    #[must_use]
    pub const fn block_id(self) -> BlockId {
        match self {
            Self::A => SUPERBLOCK_A_BLOCK,
            Self::B => SUPERBLOCK_B_BLOCK,
        }
    }

    /// Returns the alternate A/B slot so commits never overwrite the currently active superblock.
    #[must_use]
    pub const fn alternate(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    /// Deterministic slot mapping for a generation number (`even -> A`, `odd -> B`).
    #[must_use]
    pub const fn for_generation(generation: u64) -> Self {
        if generation & 1 == 0 {
            Self::A
        } else {
            Self::B
        }
    }
}

/// Lifecycle state of the `pending` system root across boots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootSlotState {
    /// No pending OS update; boot directly into `confirmed_system_root`.
    ConfirmedOnly,
    /// A new system root has been staged and has not yet been attempted on boot.
    PendingFresh,
    /// The staged `pending_system_root` was handed to a boot attempt; if that boot crashes
    /// before calling `confirm_system_root()`, the next boot falls back to `confirmed_system_root`.
    PendingTried,
}

impl BootSlotState {
    const fn to_byte(self) -> u8 {
        match self {
            Self::ConfirmedOnly => 0,
            Self::PendingFresh => 1,
            Self::PendingTried => 2,
        }
    }

    const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0 => Some(Self::ConfirmedOnly),
            1 => Some(Self::PendingFresh),
            2 => Some(Self::PendingTried),
            _ => None,
        }
    }
}

/// Root selected by the store at boot time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootTarget {
    /// Booting the newly staged `pending` OS root (must be confirmed after healthy boot).
    Pending(ContentHash),
    /// Booting the last `confirmed` OS root (either normal boot or automatic fallback).
    Confirmed(ContentHash),
    /// Store has no system root configured yet (empty/fresh medium).
    Unset,
}

/// Immutable value object encapsulating the circular append-only log geometry and bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogCursor {
    capacity: u64,
    head: u64,
    tail: u64,
    used: u64,
}

impl LogCursor {
    /// Validated primary constructor enforcing `(head + used) % capacity == tail`.
    pub fn new(capacity: u64, head: u64, tail: u64, used: u64) -> Result<Self, SuperblockFault> {
        if capacity <= u64::from(MIN_RESERVE_BLOCKS)
            || head >= capacity
            || tail >= capacity
            || used > capacity
        {
            return Err(SuperblockFault::InvalidLayout);
        }
        let expected_tail = head
            .checked_add(used)
            .ok_or(SuperblockFault::InvalidLayout)?
            % capacity;
        if expected_tail != tail {
            return Err(SuperblockFault::InvalidLayout);
        }
        Ok(Self {
            capacity,
            head,
            tail,
            used,
        })
    }

    /// Secondary constructor for an empty log of `capacity` blocks.
    pub fn empty(capacity: u64) -> Result<Self, SuperblockFault> {
        Self::new(capacity, 0, 0, 0)
    }

    /// Total blocks in the append-only log region.
    #[must_use]
    pub const fn capacity(self) -> u64 {
        self.capacity
    }

    /// Oldest live block offset in the circular log (`0..capacity`).
    #[must_use]
    pub const fn head(self) -> u64 {
        self.head
    }

    /// Next append block offset in the circular log (`0..capacity`).
    #[must_use]
    pub const fn tail(self) -> u64 {
        self.tail
    }

    /// Occupied blocks in `[head .. tail)`.
    #[must_use]
    pub const fn used(self) -> u64 {
        self.used
    }

    /// Advances `tail` and `used` by `appended` blocks.
    pub fn advance_tail(self, appended: u64) -> Result<Self, SuperblockFault> {
        let new_used = self
            .used
            .checked_add(appended)
            .ok_or(SuperblockFault::InvalidLayout)?;
        let new_tail = self
            .tail
            .checked_add(appended)
            .ok_or(SuperblockFault::InvalidLayout)?
            % self.capacity;
        Self::new(self.capacity, self.head, new_tail, new_used)
    }
}

/// Immutable value object encapsulating the `confirmed` / `previous` / `pending` OS roots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemRoots {
    boot_state: BootSlotState,
    confirmed: ContentHash,
    previous: ContentHash,
    pending: ContentHash,
}

impl SystemRoots {
    /// Validated primary constructor enforcing that `Pending*` states carry a non-zero root.
    pub fn new(
        boot_state: BootSlotState,
        confirmed: ContentHash,
        previous: ContentHash,
        pending: ContentHash,
    ) -> Result<Self, SuperblockFault> {
        if boot_state != BootSlotState::ConfirmedOnly && pending.is_zero() {
            return Err(SuperblockFault::InvalidLayout);
        }
        Ok(Self {
            boot_state,
            confirmed,
            previous,
            pending,
        })
    }

    /// Secondary constructor for an uninitialized medium with no system roots.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            boot_state: BootSlotState::ConfirmedOnly,
            confirmed: ContentHash::ZERO,
            previous: ContentHash::ZERO,
            pending: ContentHash::ZERO,
        }
    }

    /// Boot-slot lifecycle state.
    #[must_use]
    pub const fn boot_state(self) -> BootSlotState {
        self.boot_state
    }

    /// Current confirmed bootable system root.
    #[must_use]
    pub const fn confirmed(self) -> ContentHash {
        self.confirmed
    }

    /// Previous confirmed system root retained for rollback.
    #[must_use]
    pub const fn previous(self) -> ContentHash {
        self.previous
    }

    /// Staged `pending` system root (`ContentHash::ZERO` if none).
    #[must_use]
    pub const fn pending(self) -> ContentHash {
        self.pending
    }
}

/// Typed failure while decoding or loading the A/B superblock pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuperblockFault {
    /// Underlying block device failure.
    Device(DeviceFault),
    /// Magic bytes do not match `BDGRSTOR`.
    InvalidMagic,
    /// Superblock format version is unsupported.
    UnsupportedVersion(u16),
    /// SHA-256 integrity checksum mismatch (bitrot or torn write).
    ChecksumMismatch,
    /// Internal fields violate log or boot-state invariants.
    InvalidLayout,
    /// Neither Slot A nor Slot B contains a valid superblock.
    NoValidSuperblock,
}

impl From<DeviceFault> for SuperblockFault {
    fn from(fault: DeviceFault) -> Self {
        Self::Device(fault)
    }
}

impl fmt::Display for SuperblockFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Device(d) => write!(f, "superblock I/O error: {d}"),
            Self::InvalidMagic => write!(f, "invalid superblock magic"),
            Self::UnsupportedVersion(v) => write!(f, "unsupported superblock version {v}"),
            Self::ChecksumMismatch => write!(f, "superblock SHA-256 checksum mismatch"),
            Self::InvalidLayout => write!(f, "superblock layout invariant violated"),
            Self::NoValidSuperblock => write!(f, "no valid A/B superblock found on medium"),
        }
    }
}

/// Immutable value object representing a committed superblock generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Superblock {
    generation: u64,
    log: LogCursor,
    free_reserve_blocks: u32,
    system_roots: SystemRoots,
    catalog_root: ContentHash,
}

impl Superblock {
    /// Validated primary constructor for a fresh generation-0 superblock.
    pub fn fresh(log_capacity: u64, free_reserve_blocks: u32) -> Result<Self, SuperblockFault> {
        let log = LogCursor::empty(log_capacity)?;
        if free_reserve_blocks < MIN_RESERVE_BLOCKS
            || u64::from(free_reserve_blocks) >= log_capacity
        {
            return Err(SuperblockFault::InvalidLayout);
        }
        Ok(Self {
            generation: 0,
            log,
            free_reserve_blocks,
            system_roots: SystemRoots::empty(),
            catalog_root: ContentHash::ZERO,
        })
    }

    /// Returns the monotonic generation counter.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the circular [`LogCursor`] snapshot.
    #[must_use]
    pub const fn log(&self) -> LogCursor {
        self.log
    }

    /// Total number of blocks in the append-only log region (`[2 .. block_count)`).
    #[must_use]
    pub const fn log_capacity(&self) -> u64 {
        self.log.capacity()
    }

    /// Oldest live block offset in the circular log (`0..log_capacity`).
    #[must_use]
    pub const fn log_head(&self) -> u64 {
        self.log.head()
    }

    /// Next append block offset in the circular log (`0..log_capacity`).
    #[must_use]
    pub const fn log_tail(&self) -> u64 {
        self.log.tail()
    }

    /// Number of occupied blocks in `[log_head .. log_tail)`.
    #[must_use]
    pub const fn log_used(&self) -> u64 {
        self.log.used()
    }

    /// Reserved free-space blocks held back for commits and garbage collection.
    #[must_use]
    pub const fn free_reserve_blocks(&self) -> u32 {
        self.free_reserve_blocks
    }

    /// Returns the [`SystemRoots`] snapshot.
    #[must_use]
    pub const fn system_roots(&self) -> SystemRoots {
        self.system_roots
    }

    /// Current boot-slot state for the `pending` system root.
    #[must_use]
    pub const fn boot_state(&self) -> BootSlotState {
        self.system_roots.boot_state()
    }

    /// Current confirmed bootable system root.
    #[must_use]
    pub const fn confirmed_system_root(&self) -> ContentHash {
        self.system_roots.confirmed()
    }

    /// Previous confirmed system root retained for rollback.
    #[must_use]
    pub const fn previous_system_root(&self) -> ContentHash {
        self.system_roots.previous()
    }

    /// Staged `pending` system root (`ContentHash::ZERO` if none).
    #[must_use]
    pub const fn pending_system_root(&self) -> ContentHash {
        self.system_roots.pending()
    }

    /// Content hash of the committed root-and-pin catalog chunk (`ContentHash::ZERO` if empty).
    #[must_use]
    pub const fn catalog_root(&self) -> ContentHash {
        self.catalog_root
    }

    /// Returns a new [`Superblock`] representing the next generation with updated log & roots.
    pub fn next_generation(
        &self,
        log: LogCursor,
        system_roots: SystemRoots,
        catalog_root: ContentHash,
    ) -> Result<Self, SuperblockFault> {
        if log.capacity() != self.log.capacity() {
            return Err(SuperblockFault::InvalidLayout);
        }
        Ok(Self {
            generation: self
                .generation
                .checked_add(1)
                .ok_or(SuperblockFault::InvalidLayout)?,
            log,
            free_reserve_blocks: self.free_reserve_blocks,
            system_roots,
            catalog_root,
        })
    }

    /// Encodes this superblock into a checksummed 512-byte block.
    #[must_use]
    pub fn encode(&self) -> [u8; BLOCK_SIZE] {
        let mut buf = [0u8; BLOCK_SIZE];
        buf[0..8].copy_from_slice(&SUPERBLOCK_MAGIC);
        buf[8..10].copy_from_slice(&SUPERBLOCK_VERSION.to_le_bytes());
        buf[10] = self.system_roots.boot_state().to_byte();
        buf[11] = 0;
        buf[12..16].copy_from_slice(&self.free_reserve_blocks.to_le_bytes());
        buf[16..24].copy_from_slice(&self.generation.to_le_bytes());
        buf[24..32].copy_from_slice(&self.log.capacity().to_le_bytes());
        buf[32..40].copy_from_slice(&self.log.head().to_le_bytes());
        buf[40..48].copy_from_slice(&self.log.tail().to_le_bytes());
        buf[48..56].copy_from_slice(&self.log.used().to_le_bytes());
        buf[56..88].copy_from_slice(self.system_roots.confirmed().as_bytes());
        buf[88..120].copy_from_slice(self.system_roots.previous().as_bytes());
        buf[120..152].copy_from_slice(self.system_roots.pending().as_bytes());
        buf[152..184].copy_from_slice(self.catalog_root.as_bytes());

        let checksum = ContentHash::of(&buf[..CHECKSUM_OFFSET]);
        buf[CHECKSUM_OFFSET..BLOCK_SIZE].copy_from_slice(checksum.as_bytes());
        buf
    }

    /// Decodes and cryptographically verifies a 512-byte superblock block.
    pub fn decode(buf: &[u8; BLOCK_SIZE]) -> Result<Self, SuperblockFault> {
        if buf[0..8] != SUPERBLOCK_MAGIC {
            return Err(SuperblockFault::InvalidMagic);
        }
        let version = u16::from_le_bytes([buf[8], buf[9]]);
        if version != SUPERBLOCK_VERSION {
            return Err(SuperblockFault::UnsupportedVersion(version));
        }

        let expected = ContentHash::of(&buf[..CHECKSUM_OFFSET]);
        let stored = ContentHash::from_slice(&buf[CHECKSUM_OFFSET..BLOCK_SIZE])
            .ok_or(SuperblockFault::ChecksumMismatch)?;
        if expected != stored {
            return Err(SuperblockFault::ChecksumMismatch);
        }

        let boot_state = BootSlotState::from_byte(buf[10]).ok_or(SuperblockFault::InvalidLayout)?;
        let free_reserve_blocks = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]);
        let generation = u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]);
        let log_capacity = u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]);
        let log_head = u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]);
        let log_tail = u64::from_le_bytes([
            buf[40], buf[41], buf[42], buf[43], buf[44], buf[45], buf[46], buf[47],
        ]);
        let log_used = u64::from_le_bytes([
            buf[48], buf[49], buf[50], buf[51], buf[52], buf[53], buf[54], buf[55],
        ]);

        let confirmed =
            ContentHash::from_slice(&buf[56..88]).ok_or(SuperblockFault::InvalidLayout)?;
        let previous =
            ContentHash::from_slice(&buf[88..120]).ok_or(SuperblockFault::InvalidLayout)?;
        let pending =
            ContentHash::from_slice(&buf[120..152]).ok_or(SuperblockFault::InvalidLayout)?;
        let catalog_root =
            ContentHash::from_slice(&buf[152..184]).ok_or(SuperblockFault::InvalidLayout)?;

        let log = LogCursor::new(log_capacity, log_head, log_tail, log_used)?;
        if free_reserve_blocks < MIN_RESERVE_BLOCKS
            || u64::from(free_reserve_blocks) >= log.capacity()
        {
            return Err(SuperblockFault::InvalidLayout);
        }
        let system_roots = SystemRoots::new(boot_state, confirmed, previous, pending)?;

        Ok(Self {
            generation,
            log,
            free_reserve_blocks,
            system_roots,
            catalog_root,
        })
    }
}

/// Object encapsulating atomic A/B superblock loading and alternating commits on a [`BlockDevice`].
pub struct SuperblockPair<D> {
    device: D,
}

impl<D: BlockDevice> SuperblockPair<D> {
    /// Code-free primary constructor binding `device`.
    #[must_use]
    pub const fn new(device: D) -> Self {
        Self { device }
    }

    /// Reads Slot A and Slot B, returning the highest-generation cryptographically valid superblock
    /// along with the slot it was loaded from.
    pub fn load(&mut self) -> Result<(Superblock, SuperblockSlot), SuperblockFault> {
        let mut buf_a = [0u8; BLOCK_SIZE];
        let mut buf_b = [0u8; BLOCK_SIZE];
        self.device.read_block(SUPERBLOCK_A_BLOCK, &mut buf_a)?;
        self.device.read_block(SUPERBLOCK_B_BLOCK, &mut buf_b)?;

        let a = Superblock::decode(&buf_a).ok();
        let b = Superblock::decode(&buf_b).ok();

        match (a, b) {
            (Some(sa), Some(sb)) => {
                if sa.generation() >= sb.generation() {
                    Ok((sa, SuperblockSlot::A))
                } else {
                    Ok((sb, SuperblockSlot::B))
                }
            }
            (Some(sa), None) => Ok((sa, SuperblockSlot::A)),
            (None, Some(sb)) => Ok((sb, SuperblockSlot::B)),
            (None, None) => Err(SuperblockFault::NoValidSuperblock),
        }
    }

    /// Writes `superblock` to `slot` and flushes the device so the root-pointer flip is atomic.
    pub fn persist(
        &mut self,
        slot: SuperblockSlot,
        superblock: &Superblock,
    ) -> Result<(), SuperblockFault> {
        let encoded = superblock.encode();
        self.device.write_block(slot.block_id(), &encoded)?;
        self.device.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::FakeRamDisk;

    #[test]
    fn ab_superblock_selects_highest_valid_generation_and_survives_torn_alternate_slot() {
        let mut disk = FakeRamDisk::<16>::new();
        let sb0 = Superblock::fresh(14, 4).unwrap();
        SuperblockPair::new(&mut disk)
            .persist(SuperblockSlot::A, &sb0)
            .unwrap();

        let sb1 = sb0
            .next_generation(
                LogCursor::new(14, 0, 3, 3).unwrap(),
                SystemRoots::new(
                    BootSlotState::ConfirmedOnly,
                    ContentHash::of(b"sys-v1"),
                    ContentHash::ZERO,
                    ContentHash::ZERO,
                )
                .unwrap(),
                ContentHash::of(b"cat-1"),
            )
            .unwrap();
        SuperblockPair::new(&mut disk)
            .persist(SuperblockSlot::B, &sb1)
            .unwrap();

        let (loaded, slot) = SuperblockPair::new(&mut disk).load().unwrap();
        assert_eq!(loaded, sb1);
        assert_eq!(slot, SuperblockSlot::B);

        // Simulate a torn write corrupting Slot A while writing gen 2
        let sb2 = sb1
            .next_generation(
                LogCursor::new(14, 0, 5, 5).unwrap(),
                SystemRoots::new(
                    BootSlotState::PendingFresh,
                    ContentHash::of(b"sys-v1"),
                    ContentHash::ZERO,
                    ContentHash::of(b"sys-v2"),
                )
                .unwrap(),
                ContentHash::of(b"cat-2"),
            )
            .unwrap();
        let encoded2 = sb2.encode();
        disk.write_torn(SUPERBLOCK_A_BLOCK, &encoded2, 128).unwrap();

        // Recovery must reject torn Slot A and recover intact Slot B (gen 1)
        let (recovered, recovered_slot) = SuperblockPair::new(&mut disk).load().unwrap();
        assert_eq!(recovered, sb1);
        assert_eq!(recovered_slot, SuperblockSlot::B);
    }
}
