//! Hardware-blind, crash-safe, copy-on-write Merkle log store ([`LogStore`]), [`ObjectStore`]
//! contract, and composable [`CountedStore`] decorator.

use core::cell::RefCell;
use core::fmt;

use crate::catalog::{CatalogFault, RootCatalog, RootId, DEFAULT_MAX_PINS, DEFAULT_MAX_ROOTS};
use crate::chunk::{ChunkBlock, ChunkFault, ChunkKind, BRANCH_FANOUT, MAX_LEAF_PAYLOAD};
use crate::device::{BlockDevice, BlockId, DeviceFault, BLOCK_SIZE};
use crate::hash::ContentHash;
use crate::superblock::{
    BootSlotState, BootTarget, LogCursor, Superblock, SuperblockFault, SuperblockPair,
    SuperblockSlot, SystemRoots, LOG_START_BLOCK, MIN_RESERVE_BLOCKS,
};

/// Maximum Merkle tree depth supported without heap allocation (`5` levels -> up to ~253 MiB).
pub const MAX_TREE_DEPTH: usize = 5;

/// Default maximum staged chunks per RAM group-commit batch (`32`).
pub const DEFAULT_BATCH_CAP: usize = 32;

/// Maximum serialized byte size of a multi-chunk [`RootCatalog`] Merkle object (`4096` bytes,
/// sufficient for `> 120` pinned roots without heap allocation).
const MAX_ROOT_CATALOG_OBJECT_BYTES: usize = 4096;

/// Typed failure raised by [`LogStore`] and [`ObjectStore`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFault {
    /// Underlying [`BlockDevice`] error.
    Device(DeviceFault),
    /// A/B superblock validation or loading error.
    Superblock(SuperblockFault),
    /// Chunk decoding or SHA-256 verification error.
    Chunk(ChunkFault),
    /// Root catalog or pin table error.
    Catalog(CatalogFault),
    /// Medium has too few blocks or exceeds the compile-time `MAX_BLOCKS` index capacity.
    UnsupportedGeometry,
    /// RAM group-commit staging buffer is full; call `commit()` to flush the batch.
    BatchFull,
    /// Writing would consume the free-space reserve; drop/unpin roots and run GC.
    ReserveExhausted,
    /// Requested chunk hash is not present in the committed log or active batch.
    MissingChunk(ContentHash),
    /// Object root hash is zero or does not refer to a `Leaf`/`Branch` Merkle object.
    InvalidObjectRoot,
    /// Caller's output buffer is smaller than the stored object length.
    BufferTooSmall { required: usize, provided: usize },
    /// Object exceeds [`MAX_TREE_DEPTH`].
    TreeDepthExceeded,
    /// `confirm_system_root` or `rollback_system_root` called when no `pending` root is staged.
    NoPendingSystemRoot,
    /// Garbage collection requires all staged changes to be committed or discarded first.
    UncommittedChanges,
}

impl StoreFault {
    /// Extracts the underlying [`DeviceFault`] whether raised directly on log I/O or via A/B
    /// superblock persistence (`G4`).
    #[must_use]
    pub const fn device_fault(self) -> Option<DeviceFault> {
        match self {
            Self::Device(fault) | Self::Superblock(SuperblockFault::Device(fault)) => Some(fault),
            _ => None,
        }
    }
}

impl From<DeviceFault> for StoreFault {
    fn from(fault: DeviceFault) -> Self {
        Self::Device(fault)
    }
}

impl From<SuperblockFault> for StoreFault {
    fn from(fault: SuperblockFault) -> Self {
        Self::Superblock(fault)
    }
}

impl From<ChunkFault> for StoreFault {
    fn from(fault: ChunkFault) -> Self {
        Self::Chunk(fault)
    }
}

impl From<CatalogFault> for StoreFault {
    fn from(fault: CatalogFault) -> Self {
        Self::Catalog(fault)
    }
}

impl fmt::Display for StoreFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Device(d) => write!(f, "store device error: {d}"),
            Self::Superblock(s) => write!(f, "store superblock error: {s}"),
            Self::Chunk(c) => write!(f, "store chunk error: {c}"),
            Self::Catalog(c) => write!(f, "store catalog error: {c}"),
            Self::UnsupportedGeometry => write!(f, "block device geometry incompatible with store"),
            Self::BatchFull => write!(f, "RAM group-commit batch buffer is full"),
            Self::ReserveExhausted => write!(f, "free-space reserve exhausted"),
            Self::MissingChunk(h) => write!(f, "missing chunk {h}"),
            Self::InvalidObjectRoot => write!(f, "invalid object root hash"),
            Self::BufferTooSmall { required, provided } => {
                write!(f, "buffer too small: need {required} bytes, got {provided}")
            }
            Self::TreeDepthExceeded => write!(f, "Merkle tree depth exceeded"),
            Self::NoPendingSystemRoot => {
                write!(f, "no pending system root to confirm or roll back")
            }
            Self::UncommittedChanges => write!(f, "commit or discard staged batch before GC"),
        }
    }
}

/// Immutable receipt returned after a batched group commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommitReceipt {
    generation: u64,
    chunks_written: usize,
    superblock_flipped: bool,
}

impl CommitReceipt {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(generation: u64, chunks_written: usize, superblock_flipped: bool) -> Self {
        Self {
            generation,
            chunks_written,
            superblock_flipped,
        }
    }

    /// Active committed superblock generation after the commit.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Number of new unique chunks appended sequentially to the log.
    #[must_use]
    pub const fn chunks_written(&self) -> usize {
        self.chunks_written
    }

    /// `true` if the A/B superblock pointer was flipped; `false` for a no-op commit.
    #[must_use]
    pub const fn superblock_flipped(&self) -> bool {
        self.superblock_flipped
    }
}

/// Immutable report returned by [`ObjectStore::collect_garbage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GcReport {
    reclaimed_blocks: u64,
    copied_blocks: u64,
    passes: u32,
}

impl GcReport {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(reclaimed_blocks: u64, copied_blocks: u64, passes: u32) -> Self {
        Self {
            reclaimed_blocks,
            copied_blocks,
            passes,
        }
    }

    /// Number of dead log blocks reclaimed.
    #[must_use]
    pub const fn reclaimed_blocks(&self) -> u64 {
        self.reclaimed_blocks
    }

    /// Number of live chunks copied forward during compaction.
    #[must_use]
    pub const fn copied_blocks(&self) -> u64 {
        self.copied_blocks
    }

    /// Number of crash-safe A/B superblock compaction passes executed.
    #[must_use]
    pub const fn passes(&self) -> u32 {
        self.passes
    }
}

/// Immutable snapshot of store capacity and occupancy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreStats {
    generation: u64,
    log_capacity: u64,
    log_used: u64,
    free_reserve_blocks: u32,
    staged_chunks: usize,
}

impl StoreStats {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(
        generation: u64,
        log_capacity: u64,
        log_used: u64,
        free_reserve_blocks: u32,
        staged_chunks: usize,
    ) -> Self {
        Self {
            generation,
            log_capacity,
            log_used,
            free_reserve_blocks,
            staged_chunks,
        }
    }

    /// Current committed superblock generation.
    #[must_use]
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Total blocks in the append-only log region.
    #[must_use]
    pub const fn log_capacity(&self) -> u64 {
        self.log_capacity
    }

    /// Currently occupied blocks in the committed log.
    #[must_use]
    pub const fn log_used(&self) -> u64 {
        self.log_used
    }

    /// Blocks reserved for commits and garbage collection.
    #[must_use]
    pub const fn free_reserve_blocks(&self) -> u32 {
        self.free_reserve_blocks
    }

    /// Free blocks available to normal user writes (excluding the free-space reserve).
    #[must_use]
    pub const fn writable_free_blocks(&self) -> u64 {
        let free = self.log_capacity.saturating_sub(self.log_used);
        free.saturating_sub(self.free_reserve_blocks as u64)
    }

    /// Number of new unique chunks staged in the RAM group-commit buffer.
    #[must_use]
    pub const fn staged_chunks(&self) -> usize {
        self.staged_chunks
    }
}

/// Minimal high-level contract for Badger OS's content-addressed Merkle object store.
pub trait ObjectStore {
    /// Stages an opaque byte slice as a content-addressed Merkle tree in RAM.
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault>;

    /// Stages `data` anchored together with existing child object hashes `refs` in a Merkle
    /// [`ChunkKind::RefNode`] tree so GC traces all referenced objects under a single root
    /// without per-object pins (`read_object` transparently reads `data`).
    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault>;

    /// Reads and cryptographically verifies the Merkle object rooted at `root` into `out`.
    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault>;

    /// Binds container root `id` to `root` in the staged catalog (replaces prior root).
    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault>;

    /// Drops container root `id` in the staged catalog so GC can reclaim its chunks.
    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault>;

    /// Resolves container root `id` from the current view (including staged changes).
    fn resolve_root(&self, id: RootId) -> Option<ContentHash>;

    /// Explicitly pins `root` so GC retains it until [`Self::unpin_root`].
    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault>;

    /// Releases an explicit pin on `root`.
    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault>;

    /// Stages a new OS image root as `pending` (`BootSlotState::PendingFresh`).
    fn stage_system_root(&mut self, root: ContentHash) -> Result<(), StoreFault>;

    /// Confirms the staged `pending` system root as `confirmed`, retaining the prior `confirmed`
    /// root as `previous_system_root`.
    fn confirm_system_root(&mut self) -> Result<(), StoreFault>;

    /// Discards the `pending` system root without promoting it.
    fn rollback_system_root(&mut self) -> Result<(), StoreFault>;

    /// Selects the boot target on startup (`Pending` once, falling back to `Confirmed` if a prior
    /// pending boot failed to confirm).
    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault>;

    /// Flushes all staged RAM mutations in one sequential burst and atomically flips the A/B
    /// superblock root pointer.
    fn commit(&mut self) -> Result<CommitReceipt, StoreFault>;

    /// Discards all uncommitted RAM mutations.
    fn discard_batch(&mut self);

    /// Reclaims unreferenced chunks via crash-safe incremental copy-forward compaction.
    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault>;

    /// Returns current store capacity and occupancy statistics.
    fn stats(&self) -> StoreStats;
}

impl<S: ObjectStore + ?Sized> ObjectStore for &mut S {
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault> {
        (**self).put_object(data)
    }

    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        (**self).put_linked_object(data, refs)
    }

    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault> {
        (**self).read_object(root, out)
    }

    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault> {
        (**self).set_root(id, root)
    }

    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault> {
        (**self).remove_root(id)
    }

    fn resolve_root(&self, id: RootId) -> Option<ContentHash> {
        (**self).resolve_root(id)
    }

    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        (**self).pin_root(root)
    }

    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        (**self).unpin_root(root)
    }

    fn stage_system_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        (**self).stage_system_root(root)
    }

    fn confirm_system_root(&mut self) -> Result<(), StoreFault> {
        (**self).confirm_system_root()
    }

    fn rollback_system_root(&mut self) -> Result<(), StoreFault> {
        (**self).rollback_system_root()
    }

    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault> {
        (**self).begin_boot()
    }

    fn commit(&mut self) -> Result<CommitReceipt, StoreFault> {
        (**self).commit()
    }

    fn discard_batch(&mut self) {
        (**self).discard_batch();
    }

    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault> {
        (**self).collect_garbage()
    }

    fn stats(&self) -> StoreStats {
        (**self).stats()
    }
}

/// Safe `#![no_std]` interior-mutable handle sharing one [`ObjectStore`] across multiple
/// independent services (e.g. `StoreVersionedObjects` and `StoreContentIndex`) without duplicating
/// storage adapters or breaking encapsulation.
#[derive(Debug)]
pub struct SharedObjectStore<'a, S: ?Sized> {
    cell: &'a RefCell<S>,
}

impl<'a, S: ?Sized> Clone for SharedObjectStore<'a, S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<'a, S: ?Sized> Copy for SharedObjectStore<'a, S> {}

impl<'a, S: ?Sized> SharedObjectStore<'a, S> {
    /// Code-free primary constructor wrapping a shared `RefCell<S>`.
    #[must_use]
    pub const fn new(cell: &'a RefCell<S>) -> Self {
        Self { cell }
    }
}

impl<S: ObjectStore + ?Sized> ObjectStore for SharedObjectStore<'_, S> {
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault> {
        self.cell.borrow_mut().put_object(data)
    }

    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        self.cell.borrow_mut().put_linked_object(data, refs)
    }

    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault> {
        self.cell.borrow_mut().read_object(root, out)
    }

    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault> {
        self.cell.borrow_mut().set_root(id, root)
    }

    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault> {
        self.cell.borrow_mut().remove_root(id)
    }

    fn resolve_root(&self, id: RootId) -> Option<ContentHash> {
        self.cell.borrow().resolve_root(id)
    }

    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.cell.borrow_mut().pin_root(root)
    }

    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.cell.borrow_mut().unpin_root(root)
    }

    fn stage_system_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.cell.borrow_mut().stage_system_root(root)
    }

    fn confirm_system_root(&mut self) -> Result<(), StoreFault> {
        self.cell.borrow_mut().confirm_system_root()
    }

    fn rollback_system_root(&mut self) -> Result<(), StoreFault> {
        self.cell.borrow_mut().rollback_system_root()
    }

    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault> {
        self.cell.borrow_mut().begin_boot()
    }

    fn commit(&mut self) -> Result<CommitReceipt, StoreFault> {
        self.cell.borrow_mut().commit()
    }

    fn discard_batch(&mut self) {
        self.cell.borrow_mut().discard_batch();
    }

    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault> {
        self.cell.borrow_mut().collect_garbage()
    }

    fn stats(&self) -> StoreStats {
        self.cell.borrow().stats()
    }
}

/// Hardware-blind, copy-on-write, append-only Merkle log store over any [`BlockDevice`].
pub struct LogStore<
    D,
    const MAX_BLOCKS: usize,
    const BATCH_CAP: usize = DEFAULT_BATCH_CAP,
    const MAX_ROOTS: usize = DEFAULT_MAX_ROOTS,
    const MAX_PINS: usize = DEFAULT_MAX_PINS,
> {
    device: D,
    superblock: Superblock,
    active_slot: SuperblockSlot,
    slot_hashes: [Option<ContentHash>; MAX_BLOCKS],
    committed_catalog: RootCatalog<MAX_ROOTS, MAX_PINS>,
    staged_catalog: RootCatalog<MAX_ROOTS, MAX_PINS>,
    staged_boot_state: BootSlotState,
    staged_confirmed_sys: ContentHash,
    staged_previous_sys: ContentHash,
    staged_pending_sys: ContentHash,
    staged_chunks: [Option<ChunkBlock>; BATCH_CAP],
    staged_len: usize,
    staged_reclaim_commit: bool,
}

impl<
        D: BlockDevice,
        const MAX_BLOCKS: usize,
        const BATCH_CAP: usize,
        const MAX_ROOTS: usize,
        const MAX_PINS: usize,
    > LogStore<D, MAX_BLOCKS, BATCH_CAP, MAX_ROOTS, MAX_PINS>
{
    /// Formats a fresh medium with an A/B superblock at generation `0` and `free_reserve_blocks`.
    pub fn format(mut device: D, free_reserve_blocks: u32) -> Result<Self, StoreFault> {
        let total = device.block_count();
        if total <= LOG_START_BLOCK.raw() + u64::from(MIN_RESERVE_BLOCKS) {
            return Err(StoreFault::UnsupportedGeometry);
        }
        let log_capacity = total - LOG_START_BLOCK.raw();
        if log_capacity > MAX_BLOCKS as u64 {
            return Err(StoreFault::UnsupportedGeometry);
        }

        let sb = Superblock::fresh(log_capacity, free_reserve_blocks)?;
        SuperblockPair::new(&mut device).persist(SuperblockSlot::A, &sb)?;

        Ok(Self {
            device,
            superblock: sb,
            active_slot: SuperblockSlot::A,
            slot_hashes: [None; MAX_BLOCKS],
            committed_catalog: RootCatalog::new(),
            staged_catalog: RootCatalog::new(),
            staged_boot_state: sb.boot_state(),
            staged_confirmed_sys: sb.confirmed_system_root(),
            staged_previous_sys: sb.previous_system_root(),
            staged_pending_sys: sb.pending_system_root(),
            staged_chunks: [None; BATCH_CAP],
            staged_len: 0,
            staged_reclaim_commit: false,
        })
    }

    /// Mounts an existing store from `device` by selecting the highest valid A/B superblock and
    /// rebuilding the in-RAM chunk index from the committed log range.
    pub fn mount(mut device: D) -> Result<Self, StoreFault> {
        let (sb, active_slot) = SuperblockPair::new(&mut device).load()?;
        let total = device.block_count();
        if total < LOG_START_BLOCK.raw() + sb.log_capacity()
            || sb.log_capacity() > MAX_BLOCKS as u64
        {
            return Err(StoreFault::UnsupportedGeometry);
        }

        let mut slot_hashes = [None; MAX_BLOCKS];
        let mut buf = [0u8; BLOCK_SIZE];
        for i in 0..sb.log_used() {
            let offset = (sb.log_head() + i) % sb.log_capacity();
            let block_id = BlockId::new(LOG_START_BLOCK.raw() + offset);
            device.read_block(block_id, &mut buf)?;
            if let Ok(chunk) = ChunkBlock::decode(&buf) {
                slot_hashes[offset as usize] = Some(chunk.hash());
            }
        }

        let mut store = Self {
            device,
            superblock: sb,
            active_slot,
            slot_hashes,
            committed_catalog: RootCatalog::new(),
            staged_catalog: RootCatalog::new(),
            staged_boot_state: sb.boot_state(),
            staged_confirmed_sys: sb.confirmed_system_root(),
            staged_previous_sys: sb.previous_system_root(),
            staged_pending_sys: sb.pending_system_root(),
            staged_chunks: [None; BATCH_CAP],
            staged_len: 0,
            staged_reclaim_commit: false,
        };

        if !sb.catalog_root().is_zero() {
            let cat_chunk = store.load_committed_chunk(sb.catalog_root())?;
            let catalog = if cat_chunk.kind() == ChunkKind::Catalog {
                RootCatalog::decode_chunk(&cat_chunk)?
            } else {
                let mut raw = [0u8; MAX_ROOT_CATALOG_OBJECT_BYTES];
                let len = store.read_object(sb.catalog_root(), &mut raw)?;
                RootCatalog::decode_bytes(&raw[..len])?
            };
            store.committed_catalog = catalog.clone();
            store.staged_catalog = catalog;
        }

        Ok(store)
    }

    /// Returns the currently committed [`Superblock`] snapshot.
    #[must_use]
    pub const fn superblock(&self) -> &Superblock {
        &self.superblock
    }

    /// Borrows the underlying [`BlockDevice`] immutably.
    #[must_use]
    pub const fn device(&self) -> &D {
        &self.device
    }

    /// Borrows the underlying [`BlockDevice`] mutably (e.g. for fault-injection testing).
    #[must_use]
    pub fn device_mut(&mut self) -> &mut D {
        &mut self.device
    }

    /// Consumes the store and returns the underlying [`BlockDevice`].
    #[must_use]
    pub fn into_device(self) -> D {
        self.device
    }

    /// Returns `true` if `hash` is currently pinned (including staged changes).
    #[must_use]
    pub fn is_pinned(&self, hash: ContentHash) -> bool {
        self.staged_catalog.is_pinned(hash)
    }

    /// Finds the newest committed log offset holding `hash`, if present.
    fn find_committed_offset(&self, hash: ContentHash) -> Option<u64> {
        let cap = self.superblock.log_capacity();
        let head = self.superblock.log_head();
        let used = self.superblock.log_used();
        for rev in (0..used).rev() {
            let offset = (head + rev) % cap;
            if self.slot_hashes[offset as usize] == Some(hash) {
                return Some(offset);
            }
        }
        None
    }

    fn find_staged_chunk(&self, hash: ContentHash) -> Option<ChunkBlock> {
        for chunk in self.staged_chunks.iter().take(self.staged_len).flatten() {
            if chunk.hash() == hash {
                return Some(*chunk);
            }
        }
        None
    }

    fn chunk_exists(&self, hash: ContentHash) -> bool {
        self.find_staged_chunk(hash).is_some() || self.find_committed_offset(hash).is_some()
    }

    fn load_committed_chunk(&mut self, hash: ContentHash) -> Result<ChunkBlock, StoreFault> {
        let offset = self
            .find_committed_offset(hash)
            .ok_or(StoreFault::MissingChunk(hash))?;
        let block_id = BlockId::new(LOG_START_BLOCK.raw() + offset);
        let mut buf = [0u8; BLOCK_SIZE];
        self.device.read_block(block_id, &mut buf)?;
        let chunk = ChunkBlock::decode(&buf)?;
        if chunk.hash() != hash {
            return Err(StoreFault::Chunk(ChunkFault::HashMismatch));
        }
        Ok(chunk)
    }

    fn load_chunk(&mut self, hash: ContentHash) -> Result<ChunkBlock, StoreFault> {
        if let Some(chunk) = self.find_staged_chunk(hash) {
            return Ok(chunk);
        }
        self.load_committed_chunk(hash)
    }

    /// Stages `chunk` in RAM if its [`ContentHash`] is not already present (automatic deduplication).
    fn stage_chunk(&mut self, chunk: ChunkBlock) -> Result<ContentHash, StoreFault> {
        let hash = chunk.hash();
        if self.chunk_exists(hash) {
            return Ok(hash);
        }
        if self.staged_len >= BATCH_CAP {
            return Err(StoreFault::BatchFull);
        }
        self.staged_chunks[self.staged_len] = Some(chunk);
        self.staged_len += 1;
        Ok(hash)
    }

    fn has_staged_changes(&self) -> bool {
        self.staged_len > 0
            || self.staged_catalog != self.committed_catalog
            || self.staged_boot_state != self.superblock.boot_state()
            || self.staged_confirmed_sys != self.superblock.confirmed_system_root()
            || self.staged_previous_sys != self.superblock.previous_system_root()
            || self.staged_pending_sys != self.superblock.pending_system_root()
    }

    fn rollback_staged_to(&mut self, checkpoint_len: usize) {
        for slot in &mut self.staged_chunks[checkpoint_len..self.staged_len] {
            *slot = None;
        }
        self.staged_len = checkpoint_len;
    }

    fn stage_ref_tree(
        &mut self,
        payload_root: ContentHash,
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        const MAX_REF_LEVEL_NODES: usize = 64;
        let mut level = [ContentHash::ZERO; MAX_REF_LEVEL_NODES];
        let mut level_len = 0usize;

        let mut group = [ContentHash::ZERO; BRANCH_FANOUT];
        let mut group_len = 1usize;
        group[0] = payload_root;

        for &child in refs {
            if group_len == BRANCH_FANOUT {
                if level_len >= MAX_REF_LEVEL_NODES {
                    return Err(StoreFault::TreeDepthExceeded);
                }
                level[level_len] = self.stage_chunk(ChunkBlock::ref_node(&group[..group_len])?)?;
                level_len += 1;
                group_len = 0;
            }
            group[group_len] = child;
            group_len += 1;
        }
        if group_len > 0 {
            if level_len >= MAX_REF_LEVEL_NODES {
                return Err(StoreFault::TreeDepthExceeded);
            }
            level[level_len] = self.stage_chunk(ChunkBlock::ref_node(&group[..group_len])?)?;
            level_len += 1;
        }

        let mut depth = 1usize;
        while level_len > 1 {
            if depth >= MAX_TREE_DEPTH {
                return Err(StoreFault::TreeDepthExceeded);
            }
            let mut next = [ContentHash::ZERO; MAX_REF_LEVEL_NODES];
            let mut next_len = 0usize;
            let mut idx = 0usize;
            while idx < level_len {
                let end = (idx + BRANCH_FANOUT).min(level_len);
                next[next_len] = self.stage_chunk(ChunkBlock::ref_node(&level[idx..end])?)?;
                next_len += 1;
                idx = end;
            }
            level = next;
            level_len = next_len;
            depth += 1;
        }

        Ok(level[0])
    }

    fn mark_tree_live(
        &mut self,
        root: ContentHash,
        live_slots: &mut [bool; MAX_BLOCKS],
    ) -> Result<(), StoreFault> {
        if root.is_zero() {
            return Ok(());
        }
        const MAX_TRAVERSAL_DEPTH: usize = MAX_TREE_DEPTH * 2;
        let mut stack = [(ContentHash::ZERO, 0usize); MAX_TRAVERSAL_DEPTH];

        let root_offset = self
            .find_committed_offset(root)
            .ok_or(StoreFault::MissingChunk(root))?;
        if live_slots[root_offset as usize] {
            return Ok(());
        }
        live_slots[root_offset as usize] = true;

        let root_chunk = self.load_committed_chunk(root)?;
        if !matches!(root_chunk.kind(), ChunkKind::Branch | ChunkKind::RefNode) {
            return Ok(());
        }
        stack[0] = (root, 0);
        let mut depth = 1usize;

        while depth > 0 {
            let (node_hash, child_idx) = stack[depth - 1];
            let node = self.load_committed_chunk(node_hash)?;
            let child_count = match node.kind() {
                ChunkKind::Branch => node.branch_child_count()?,
                ChunkKind::RefNode => node.ref_child_count()?,
                _ => 0,
            };
            if child_idx >= child_count {
                depth -= 1;
                continue;
            }
            stack[depth - 1].1 += 1;

            let child_hash = match node.kind() {
                ChunkKind::Branch => node.branch_child(child_idx)?,
                ChunkKind::RefNode => node.ref_child(child_idx)?,
                _ => continue,
            };
            let child_offset = self
                .find_committed_offset(child_hash)
                .ok_or(StoreFault::MissingChunk(child_hash))?;
            if live_slots[child_offset as usize] {
                continue;
            }
            live_slots[child_offset as usize] = true;

            let child = self.load_committed_chunk(child_hash)?;
            if matches!(child.kind(), ChunkKind::Branch | ChunkKind::RefNode) {
                if depth >= MAX_TRAVERSAL_DEPTH {
                    return Err(StoreFault::TreeDepthExceeded);
                }
                stack[depth] = (child_hash, 0);
                depth += 1;
            }
        }
        Ok(())
    }
}

impl<
        D: BlockDevice,
        const MAX_BLOCKS: usize,
        const BATCH_CAP: usize,
        const MAX_ROOTS: usize,
        const MAX_PINS: usize,
    > ObjectStore for LogStore<D, MAX_BLOCKS, BATCH_CAP, MAX_ROOTS, MAX_PINS>
{
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault> {
        let checkpoint_len = self.staged_len;
        let result = (|| -> Result<ContentHash, StoreFault> {
            if data.len() <= MAX_LEAF_PAYLOAD {
                let leaf = ChunkBlock::leaf(data)?;
                return self.stage_chunk(leaf);
            }

            let mut levels = [[ContentHash::ZERO; BRANCH_FANOUT]; MAX_TREE_DEPTH];
            let mut level_lens = [0usize; MAX_TREE_DEPTH];
            let mut level_bytes = [0u64; MAX_TREE_DEPTH];

            let mut offset = 0usize;
            while offset < data.len() {
                let end = (offset + MAX_LEAF_PAYLOAD).min(data.len());
                let slice = &data[offset..end];
                let leaf = ChunkBlock::leaf(slice)?;
                let mut carry_hash = self.stage_chunk(leaf)?;
                let mut carry_bytes = slice.len() as u64;
                offset = end;

                let mut lvl = 0usize;
                loop {
                    if lvl >= MAX_TREE_DEPTH {
                        return Err(StoreFault::TreeDepthExceeded);
                    }
                    let idx = level_lens[lvl];
                    levels[lvl][idx] = carry_hash;
                    level_lens[lvl] += 1;
                    level_bytes[lvl] = level_bytes[lvl]
                        .checked_add(carry_bytes)
                        .ok_or(StoreFault::TreeDepthExceeded)?;

                    if level_lens[lvl] < BRANCH_FANOUT {
                        break;
                    }
                    let branch =
                        ChunkBlock::branch(level_bytes[lvl], &levels[lvl][..BRANCH_FANOUT])?;
                    carry_hash = self.stage_chunk(branch)?;
                    carry_bytes = level_bytes[lvl];
                    level_lens[lvl] = 0;
                    level_bytes[lvl] = 0;
                    lvl += 1;
                }
            }

            let mut highest = 0usize;
            for (lvl, &len) in level_lens.iter().enumerate() {
                if len > 0 {
                    highest = lvl;
                }
            }

            let mut lvl = 0usize;
            while lvl <= highest {
                let len = level_lens[lvl];
                if len == 0 {
                    lvl += 1;
                    continue;
                }
                if lvl == highest && len == 1 {
                    return Ok(levels[lvl][0]);
                }
                let branch = ChunkBlock::branch(level_bytes[lvl], &levels[lvl][..len])?;
                let hash = self.stage_chunk(branch)?;
                let bytes = level_bytes[lvl];
                let next = lvl + 1;
                if next >= MAX_TREE_DEPTH {
                    return Err(StoreFault::TreeDepthExceeded);
                }
                let idx = level_lens[next];
                if idx >= BRANCH_FANOUT {
                    return Err(StoreFault::TreeDepthExceeded);
                }
                levels[next][idx] = hash;
                level_lens[next] += 1;
                level_bytes[next] = level_bytes[next]
                    .checked_add(bytes)
                    .ok_or(StoreFault::TreeDepthExceeded)?;
                if next > highest {
                    highest = next;
                }
                lvl += 1;
            }

            Err(StoreFault::TreeDepthExceeded)
        })();

        if result.is_err() {
            self.rollback_staged_to(checkpoint_len);
        }
        result
    }

    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        let checkpoint_len = self.staged_len;
        let result = (|| -> Result<ContentHash, StoreFault> {
            let payload_root = self.put_object(data)?;
            if refs.is_empty() {
                return Ok(payload_root);
            }
            for &child in refs {
                if child.is_zero() || !self.chunk_exists(child) {
                    return Err(StoreFault::MissingChunk(child));
                }
            }
            self.stage_ref_tree(payload_root, refs)
        })();

        if result.is_err() {
            self.rollback_staged_to(checkpoint_len);
        }
        result
    }

    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault> {
        if root.is_zero() {
            return Err(StoreFault::InvalidObjectRoot);
        }
        let mut current = root;
        let mut root_chunk = self.load_chunk(current)?;
        let mut hops = 0usize;
        while root_chunk.kind() == ChunkKind::RefNode {
            if hops >= MAX_TREE_DEPTH {
                return Err(StoreFault::TreeDepthExceeded);
            }
            current = root_chunk.ref_child(0)?;
            root_chunk = self.load_chunk(current)?;
            hops += 1;
        }
        match root_chunk.kind() {
            ChunkKind::Leaf => {
                let payload = root_chunk.payload();
                if out.len() < payload.len() {
                    return Err(StoreFault::BufferTooSmall {
                        required: payload.len(),
                        provided: out.len(),
                    });
                }
                out[..payload.len()].copy_from_slice(payload);
                Ok(payload.len())
            }
            ChunkKind::Branch => {
                let expected_total = usize::try_from(root_chunk.branch_total_bytes()?)
                    .map_err(|_| StoreFault::TreeDepthExceeded)?;
                if out.len() < expected_total {
                    return Err(StoreFault::BufferTooSmall {
                        required: expected_total,
                        provided: out.len(),
                    });
                }

                let mut stack = [(ContentHash::ZERO, 0usize); MAX_TREE_DEPTH];
                stack[0] = (current, 0);
                let mut depth = 1usize;
                let mut written = 0usize;

                while depth > 0 {
                    let (branch_hash, child_idx) = stack[depth - 1];
                    let branch = self.load_chunk(branch_hash)?;
                    let count = branch.branch_child_count()?;
                    if child_idx >= count {
                        depth -= 1;
                        continue;
                    }
                    stack[depth - 1].1 += 1;

                    let child_hash = branch.branch_child(child_idx)?;
                    let child = self.load_chunk(child_hash)?;
                    match child.kind() {
                        ChunkKind::Leaf => {
                            let payload = child.payload();
                            if written + payload.len() > out.len() {
                                return Err(StoreFault::Chunk(ChunkFault::InvalidPayloadLength));
                            }
                            out[written..written + payload.len()].copy_from_slice(payload);
                            written += payload.len();
                        }
                        ChunkKind::Branch => {
                            if depth >= MAX_TREE_DEPTH {
                                return Err(StoreFault::TreeDepthExceeded);
                            }
                            stack[depth] = (child_hash, 0);
                            depth += 1;
                        }
                        ChunkKind::Catalog | ChunkKind::RefNode => {
                            return Err(StoreFault::Chunk(ChunkFault::InvalidKind));
                        }
                    }
                }

                if written != expected_total {
                    return Err(StoreFault::Chunk(ChunkFault::InvalidPayloadLength));
                }
                Ok(written)
            }
            ChunkKind::Catalog | ChunkKind::RefNode => Err(StoreFault::InvalidObjectRoot),
        }
    }

    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault> {
        if root.is_zero() {
            return Err(StoreFault::Catalog(CatalogFault::ZeroHash));
        }
        if !self.chunk_exists(root) {
            return Err(StoreFault::MissingChunk(root));
        }
        self.staged_catalog.set_root(id, root)?;
        Ok(())
    }

    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault> {
        let old = self.staged_catalog.remove_root(id)?;
        self.staged_reclaim_commit = true;
        Ok(old)
    }

    fn resolve_root(&self, id: RootId) -> Option<ContentHash> {
        self.staged_catalog.resolve(id)
    }

    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        if root.is_zero() {
            return Err(StoreFault::Catalog(CatalogFault::ZeroHash));
        }
        if !self.chunk_exists(root) {
            return Err(StoreFault::MissingChunk(root));
        }
        self.staged_catalog.pin(root)?;
        Ok(())
    }

    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.staged_catalog.unpin(root)?;
        self.staged_reclaim_commit = true;
        Ok(())
    }

    fn stage_system_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        if root.is_zero() {
            return Err(StoreFault::InvalidObjectRoot);
        }
        if !self.chunk_exists(root) {
            return Err(StoreFault::MissingChunk(root));
        }
        self.staged_pending_sys = root;
        self.staged_boot_state = BootSlotState::PendingFresh;
        Ok(())
    }

    fn confirm_system_root(&mut self) -> Result<(), StoreFault> {
        if self.staged_pending_sys.is_zero() {
            return Err(StoreFault::NoPendingSystemRoot);
        }
        self.staged_previous_sys = self.staged_confirmed_sys;
        self.staged_confirmed_sys = self.staged_pending_sys;
        self.staged_pending_sys = ContentHash::ZERO;
        self.staged_boot_state = BootSlotState::ConfirmedOnly;
        self.staged_reclaim_commit = true;
        Ok(())
    }

    fn rollback_system_root(&mut self) -> Result<(), StoreFault> {
        if self.staged_pending_sys.is_zero() {
            return Err(StoreFault::NoPendingSystemRoot);
        }
        self.staged_pending_sys = ContentHash::ZERO;
        self.staged_boot_state = BootSlotState::ConfirmedOnly;
        self.staged_reclaim_commit = true;
        Ok(())
    }

    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault> {
        if self.has_staged_changes() {
            return Err(StoreFault::UncommittedChanges);
        }
        match self.superblock.boot_state() {
            BootSlotState::ConfirmedOnly => {
                let confirmed = self.superblock.confirmed_system_root();
                if confirmed.is_zero() {
                    Ok(BootTarget::Unset)
                } else {
                    Ok(BootTarget::Confirmed(confirmed))
                }
            }
            BootSlotState::PendingFresh => {
                let pending = self.superblock.pending_system_root();
                self.staged_boot_state = BootSlotState::PendingTried;
                self.staged_reclaim_commit = true;
                self.commit()?;
                Ok(BootTarget::Pending(pending))
            }
            BootSlotState::PendingTried => {
                // Previous boot of `pending` failed to confirm -> automatic fallback to `confirmed`
                self.staged_pending_sys = ContentHash::ZERO;
                self.staged_boot_state = BootSlotState::ConfirmedOnly;
                self.staged_reclaim_commit = true;
                self.commit()?;
                let confirmed = self.superblock.confirmed_system_root();
                if confirmed.is_zero() {
                    Ok(BootTarget::Unset)
                } else {
                    Ok(BootTarget::Confirmed(confirmed))
                }
            }
        }
    }

    fn commit(&mut self) -> Result<CommitReceipt, StoreFault> {
        if !self.has_staged_changes() {
            return Ok(CommitReceipt::new(self.superblock.generation(), 0, false));
        }

        // Encode single-chunk catalogs locally so a full BATCH_CAP never triggers BatchFull, while
        // seamlessly spilling large catalogs (> 472 bytes, e.g. > 12 pins) into a multi-chunk
        // Merkle object so root/pin tables scale cleanly without a 1-block ceiling.
        let prev_staged_len = self.staged_len;
        let (new_catalog_root, extra_catalog_chunk) =
            if self.staged_catalog == self.committed_catalog {
                (self.superblock.catalog_root(), None)
            } else if self.staged_catalog.is_empty() {
                (ContentHash::ZERO, None)
            } else if self.staged_catalog.encoded_len() <= MAX_LEAF_PAYLOAD {
                let cat_chunk = self.staged_catalog.encode_chunk()?;
                let hash = cat_chunk.hash();
                if self.chunk_exists(hash) {
                    (hash, None)
                } else {
                    (hash, Some(cat_chunk))
                }
            } else {
                let mut raw = [0u8; MAX_ROOT_CATALOG_OBJECT_BYTES];
                let len = self.staged_catalog.encode_bytes(&mut raw)?;
                let hash = match self.put_object(&raw[..len]) {
                    Ok(h) => h,
                    Err(err) => {
                        self.rollback_staged_to(prev_staged_len);
                        return Err(err);
                    }
                };
                (hash, None)
            };

        let log_cap = self.superblock.log_capacity();
        let log_used = self.superblock.log_used();
        let free_slots = log_cap.saturating_sub(log_used);
        let extra_len = usize::from(extra_catalog_chunk.is_some());
        let total_to_write = self.staged_len + extra_len;
        let needed = total_to_write as u64;
        let reserve = u64::from(self.superblock.free_reserve_blocks());

        let allow_reserve_dip = self.staged_reclaim_commit && prev_staged_len == 0;
        if (allow_reserve_dip && needed >= free_slots)
            || (!allow_reserve_dip && needed.saturating_add(reserve) > free_slots)
        {
            self.rollback_staged_to(prev_staged_len);
            return Err(StoreFault::ReserveExhausted);
        }

        let start_tail = self.superblock.log_tail();
        for i in 0..self.staged_len {
            let chunk = self.staged_chunks[i].ok_or(StoreFault::Chunk(ChunkFault::InvalidKind))?;
            let offset = (start_tail + i as u64) % log_cap;
            let block_id = BlockId::new(LOG_START_BLOCK.raw() + offset);
            self.device.write_block(block_id, &chunk.encode())?;
        }
        if let Some(cat_chunk) = extra_catalog_chunk {
            let offset = (start_tail + self.staged_len as u64) % log_cap;
            let block_id = BlockId::new(LOG_START_BLOCK.raw() + offset);
            self.device.write_block(block_id, &cat_chunk.encode())?;
        }
        if total_to_write > 0 {
            self.device.flush()?;
        }

        let next_log = self.superblock.log().advance_tail(needed)?;
        let next_roots = SystemRoots::new(
            self.staged_boot_state,
            self.staged_confirmed_sys,
            self.staged_previous_sys,
            self.staged_pending_sys,
        )?;
        let next_sb = self
            .superblock
            .next_generation(next_log, next_roots, new_catalog_root)?;

        let target_slot = self.active_slot.alternate();
        SuperblockPair::new(&mut self.device).persist(target_slot, &next_sb)?;

        // Commit is now durable on disk; update in-RAM committed state
        for i in 0..self.staged_len {
            if let Some(chunk) = self.staged_chunks[i].take() {
                let offset = (start_tail + i as u64) % log_cap;
                self.slot_hashes[offset as usize] = Some(chunk.hash());
            }
        }
        if let Some(cat_chunk) = extra_catalog_chunk {
            let offset = (start_tail + self.staged_len as u64) % log_cap;
            self.slot_hashes[offset as usize] = Some(cat_chunk.hash());
        }
        self.staged_len = 0;
        self.staged_reclaim_commit = false;
        self.superblock = next_sb;
        self.active_slot = target_slot;
        self.committed_catalog = self.staged_catalog.clone();

        Ok(CommitReceipt::new(
            next_sb.generation(),
            total_to_write,
            true,
        ))
    }

    fn discard_batch(&mut self) {
        for slot in &mut self.staged_chunks[..self.staged_len] {
            *slot = None;
        }
        self.staged_len = 0;
        self.staged_reclaim_commit = false;
        self.staged_catalog = self.committed_catalog.clone();
        self.staged_boot_state = self.superblock.boot_state();
        self.staged_confirmed_sys = self.superblock.confirmed_system_root();
        self.staged_previous_sys = self.superblock.previous_system_root();
        self.staged_pending_sys = self.superblock.pending_system_root();
    }

    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault> {
        if self.has_staged_changes() {
            return Err(StoreFault::UncommittedChanges);
        }

        let log_cap = self.superblock.log_capacity();
        let initial_used = self.superblock.log_used();
        if initial_used == 0 {
            return Ok(GcReport::new(0, 0, 0));
        }

        // 1. Mark all reachable chunks from system roots, catalog, container roots, and pins
        let mut live_slots = [false; MAX_BLOCKS];
        self.mark_tree_live(self.superblock.confirmed_system_root(), &mut live_slots)?;
        self.mark_tree_live(self.superblock.previous_system_root(), &mut live_slots)?;
        self.mark_tree_live(self.superblock.pending_system_root(), &mut live_slots)?;

        self.mark_tree_live(self.superblock.catalog_root(), &mut live_slots)?;

        let mut root_hashes = [ContentHash::ZERO; MAX_ROOTS];
        let mut root_count = 0usize;
        for (_, h) in self.committed_catalog.roots() {
            root_hashes[root_count] = h;
            root_count += 1;
        }
        for &h in &root_hashes[..root_count] {
            self.mark_tree_live(h, &mut live_slots)?;
        }

        let mut pin_hashes = [ContentHash::ZERO; MAX_PINS];
        let mut pin_count = 0usize;
        for h in self.committed_catalog.pins() {
            pin_hashes[pin_count] = h;
            pin_count += 1;
        }
        for &h in &pin_hashes[..pin_count] {
            self.mark_tree_live(h, &mut live_slots)?;
        }

        let mut live_count = 0u64;
        for i in 0..initial_used {
            let off = (self.superblock.log_head() + i) % log_cap;
            if live_slots[off as usize] {
                live_count += 1;
            }
        }
        if live_count == initial_used {
            return Ok(GcReport::new(0, 0, 0));
        }

        // 2. Crash-safe incremental copy-forward compaction:
        //    Never writes inside [committed_head .. committed_tail) before flipping the superblock.
        let mut remaining_to_scan = initial_used;
        let mut total_reclaimed = 0u64;
        let mut total_copied = 0u64;
        let mut passes = 0u32;
        let mut buf = [0u8; BLOCK_SIZE];

        while remaining_to_scan > 0 {
            let mut cur_head = self.superblock.log_head();
            let mut cur_tail = self.superblock.log_tail();
            let mut cur_used = self.superblock.log_used();
            let mut untouched_free = log_cap.saturating_sub(cur_used);
            let mut copied_this_pass = 0u64;
            let mut reclaimed_this_pass = 0u64;

            // Shadow updates so in-RAM state is only committed after superblock persist succeeds
            let mut next_hashes = self.slot_hashes;
            let mut next_live = live_slots;

            while remaining_to_scan > 0 {
                let head_idx = cur_head as usize;
                if !next_live[head_idx] {
                    next_hashes[head_idx] = None;
                    cur_head = (cur_head + 1) % log_cap;
                    cur_used -= 1;
                    remaining_to_scan -= 1;
                    reclaimed_this_pass += 1;
                } else {
                    if untouched_free == 0 {
                        break;
                    }
                    let src_block = BlockId::new(LOG_START_BLOCK.raw() + cur_head);
                    let dst_block = BlockId::new(LOG_START_BLOCK.raw() + cur_tail);
                    self.device.read_block(src_block, &mut buf)?;
                    self.device.write_block(dst_block, &buf)?;

                    next_hashes[cur_tail as usize] = next_hashes[head_idx];
                    next_live[cur_tail as usize] = true;
                    next_hashes[head_idx] = None;
                    next_live[head_idx] = false;

                    cur_head = (cur_head + 1) % log_cap;
                    cur_tail = (cur_tail + 1) % log_cap;
                    untouched_free -= 1;
                    remaining_to_scan -= 1;
                    copied_this_pass += 1;
                }
            }

            if copied_this_pass == 0 && reclaimed_this_pass == 0 {
                return Err(StoreFault::ReserveExhausted);
            }

            if copied_this_pass > 0 {
                self.device.flush()?;
            }

            let next_sb = self.superblock.next_generation(
                LogCursor::new(log_cap, cur_head, cur_tail, cur_used)?,
                self.superblock.system_roots(),
                self.superblock.catalog_root(),
            )?;
            let target_slot = self.active_slot.alternate();
            SuperblockPair::new(&mut self.device).persist(target_slot, &next_sb)?;

            self.superblock = next_sb;
            self.active_slot = target_slot;
            self.slot_hashes = next_hashes;
            live_slots = next_live;

            total_reclaimed += reclaimed_this_pass;
            total_copied += copied_this_pass;
            passes += 1;
        }

        Ok(GcReport::new(total_reclaimed, total_copied, passes))
    }

    fn stats(&self) -> StoreStats {
        StoreStats::new(
            self.superblock.generation(),
            self.superblock.log_capacity(),
            self.superblock.log_used(),
            self.superblock.free_reserve_blocks(),
            self.staged_len,
        )
    }
}

/// Composable Elegant Objects telemetry decorator counting [`ObjectStore`] operations.
pub struct CountedStore<S> {
    inner: S,
    puts: u64,
    reads: u64,
    commits: u64,
    gc_runs: u64,
}

impl<S> CountedStore<S> {
    /// Code-free primary constructor.
    #[must_use]
    pub const fn new(inner: S) -> Self {
        Self {
            inner,
            puts: 0,
            reads: 0,
            commits: 0,
            gc_runs: 0,
        }
    }

    /// Total `put_object` calls.
    #[must_use]
    pub const fn puts(&self) -> u64 {
        self.puts
    }

    /// Total `read_object` calls.
    #[must_use]
    pub const fn reads(&self) -> u64 {
        self.reads
    }

    /// Total `commit` calls.
    #[must_use]
    pub const fn commits(&self) -> u64 {
        self.commits
    }

    /// Total `collect_garbage` calls.
    #[must_use]
    pub const fn gc_runs(&self) -> u64 {
        self.gc_runs
    }

    /// Borrows the wrapped store immutably.
    #[must_use]
    pub const fn inner(&self) -> &S {
        &self.inner
    }

    /// Borrows the wrapped store mutably.
    #[must_use]
    pub fn inner_mut(&mut self) -> &mut S {
        &mut self.inner
    }

    /// Consumes the decorator and returns the wrapped store.
    #[must_use]
    pub fn into_inner(self) -> S {
        self.inner
    }
}

impl<S: ObjectStore> ObjectStore for CountedStore<S> {
    fn put_object(&mut self, data: &[u8]) -> Result<ContentHash, StoreFault> {
        self.puts = self.puts.saturating_add(1);
        self.inner.put_object(data)
    }

    fn put_linked_object(
        &mut self,
        data: &[u8],
        refs: &[ContentHash],
    ) -> Result<ContentHash, StoreFault> {
        self.puts = self.puts.saturating_add(1);
        self.inner.put_linked_object(data, refs)
    }

    fn read_object(&mut self, root: ContentHash, out: &mut [u8]) -> Result<usize, StoreFault> {
        self.reads = self.reads.saturating_add(1);
        self.inner.read_object(root, out)
    }

    fn set_root(&mut self, id: RootId, root: ContentHash) -> Result<(), StoreFault> {
        self.inner.set_root(id, root)
    }

    fn remove_root(&mut self, id: RootId) -> Result<ContentHash, StoreFault> {
        self.inner.remove_root(id)
    }

    fn resolve_root(&self, id: RootId) -> Option<ContentHash> {
        self.inner.resolve_root(id)
    }

    fn pin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.inner.pin_root(root)
    }

    fn unpin_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.inner.unpin_root(root)
    }

    fn stage_system_root(&mut self, root: ContentHash) -> Result<(), StoreFault> {
        self.inner.stage_system_root(root)
    }

    fn confirm_system_root(&mut self) -> Result<(), StoreFault> {
        self.inner.confirm_system_root()
    }

    fn rollback_system_root(&mut self) -> Result<(), StoreFault> {
        self.inner.rollback_system_root()
    }

    fn begin_boot(&mut self) -> Result<BootTarget, StoreFault> {
        self.inner.begin_boot()
    }

    fn commit(&mut self) -> Result<CommitReceipt, StoreFault> {
        self.commits = self.commits.saturating_add(1);
        self.inner.commit()
    }

    fn discard_batch(&mut self) {
        self.inner.discard_batch();
    }

    fn collect_garbage(&mut self) -> Result<GcReport, StoreFault> {
        self.gc_runs = self.gc_runs.saturating_add(1);
        self.inner.collect_garbage()
    }

    fn stats(&self) -> StoreStats {
        self.inner.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{CountedDevice, CrashInjectedDevice, CrashPolicy, FakeRamDisk};

    #[test]
    fn merkle_multi_level_object_roundtrips_deduplicates_and_batches_group_commits() {
        let disk = CountedDevice::new(FakeRamDisk::<128>::new());
        let mut store = CountedStore::new(LogStore::<_, 126, 64>::format(disk, 8).unwrap());
        store.inner_mut().device_mut().reset_counters();

        // Build a 10 KiB payload (> 14 * 472 bytes -> depth-2 Merkle tree!)
        let mut payload = [0u8; 10_000];
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte = ((i * 31) ^ (i >> 3)) as u8;
        }

        let root_a = store.put_object(&payload).unwrap();
        // Putting the exact same payload again deduplicates 100% in RAM!
        let root_a_dup = store.put_object(&payload).unwrap();
        assert_eq!(root_a, root_a_dup);

        // Stage a second small object and bind both roots in ONE group commit
        let small = store.put_object(b"container-metadata").unwrap();
        store.set_root(RootId::new(1), root_a).unwrap();
        store.set_root(RootId::new(2), small).unwrap();

        // Zero disk writes before commit!
        assert_eq!(store.inner().device().writes(), 0);
        assert_eq!(store.inner().device().superblock_writes(), 0);

        let receipt = store.commit().unwrap();
        assert_eq!(receipt.generation(), 1);
        assert!(receipt.superblock_flipped());
        // Flash-wear check: exactly ONE superblock write for the entire batched group commit
        assert_eq!(store.inner().device().superblock_writes(), 1);
        assert_eq!(store.puts(), 3);
        assert_eq!(store.commits(), 1);

        // No-op commit performs zero writes
        let noop = store.commit().unwrap();
        assert!(!noop.superblock_flipped());
        assert_eq!(noop.chunks_written(), 0);
        assert_eq!(store.inner().device().superblock_writes(), 1);

        // Remount from disk and verify full Merkle payload
        let raw_disk = store.into_inner().into_device().into_inner();
        let mut remounted = LogStore::<_, 126, 64>::mount(raw_disk).unwrap();
        assert_eq!(remounted.resolve_root(RootId::new(1)), Some(root_a));
        assert_eq!(remounted.resolve_root(RootId::new(2)), Some(small));

        let mut read_back = [0u8; 10_000];
        let n = remounted.read_object(root_a, &mut read_back).unwrap();
        assert_eq!(n, 10_000);
        assert_eq!(read_back, payload);
    }

    #[test]
    fn pending_confirmed_system_roots_fallback_on_unconfirmed_boot_and_retain_previous() {
        let disk = FakeRamDisk::<64>::new();
        let mut store = LogStore::<_, 62>::format(disk, 6).unwrap();

        // Install OS v1 and confirm it
        let sys_v1 = store.put_object(b"badger-os-kernel-v1").unwrap();
        store.stage_system_root(sys_v1).unwrap();
        store.commit().unwrap();

        assert_eq!(store.begin_boot().unwrap(), BootTarget::Pending(sys_v1));
        store.confirm_system_root().unwrap();
        store.commit().unwrap();
        assert_eq!(store.begin_boot().unwrap(), BootTarget::Confirmed(sys_v1));

        // Stage OS v2 as pending
        let sys_v2 = store.put_object(b"badger-os-kernel-v2-broken").unwrap();
        store.stage_system_root(sys_v2).unwrap();
        store.commit().unwrap();

        // Boot attempt #1 tries pending v2, then "crashes" (remount without confirm_system_root)
        assert_eq!(store.begin_boot().unwrap(), BootTarget::Pending(sys_v2));
        let disk = store.into_device();

        // Boot attempt #2 after crash automatically falls back to confirmed v1!
        let mut rebooted = LogStore::<_, 62>::mount(disk).unwrap();
        assert_eq!(
            rebooted.begin_boot().unwrap(),
            BootTarget::Confirmed(sys_v1)
        );
        assert!(rebooted.superblock().pending_system_root().is_zero());

        // Stage OS v3 and confirm it -> v1 becomes previous_system_root
        let sys_v3 = rebooted.put_object(b"badger-os-kernel-v3-good").unwrap();
        rebooted.stage_system_root(sys_v3).unwrap();
        rebooted.commit().unwrap();
        assert_eq!(rebooted.begin_boot().unwrap(), BootTarget::Pending(sys_v3));
        rebooted.confirm_system_root().unwrap();
        rebooted.commit().unwrap();

        assert_eq!(rebooted.superblock().confirmed_system_root(), sys_v3);
        assert_eq!(rebooted.superblock().previous_system_root(), sys_v1);
        assert!(rebooted.superblock().pending_system_root().is_zero());
    }

    #[test]
    fn root_pinning_free_space_reserve_and_gc_reclaim_dead_chunks_even_when_full() {
        // Small medium: 2 superblocks + 14 log blocks, reserve = 4 -> 10 writable blocks
        let disk = FakeRamDisk::<16>::new();
        let mut store = LogStore::<_, 14, 16>::format(disk, 4).unwrap();

        // Write 8 unique 1-block objects + 1 catalog chunk = 9 blocks used (1 writable left)
        let mut hashes = [ContentHash::ZERO; 8];
        for (i, slot) in hashes.iter_mut().enumerate() {
            let data = [i as u8 + 1; 64];
            *slot = store.put_object(&data).unwrap();
        }
        // Bind only hashes[0] as container 1, pin hashes[1], leave hashes[2..8] unreferenced
        store.set_root(RootId::new(1), hashes[0]).unwrap();
        store.pin_root(hashes[1]).unwrap();
        store.commit().unwrap();
        assert_eq!(store.stats().log_used(), 9);

        // Attempting to write 2 more blocks hits the free-space reserve!
        store.put_object(&[0xaa; 64]).unwrap();
        store.put_object(&[0xbb; 64]).unwrap();
        assert_eq!(store.commit(), Err(StoreFault::ReserveExhausted));
        store.discard_batch();

        // GC reclaims the 6 unreferenced chunks while keeping container 1 + pinned hashes[1] + catalog
        let gc = store.collect_garbage().unwrap();
        assert_eq!(gc.reclaimed_blocks(), 6);
        assert_eq!(store.stats().log_used(), 3); // hashes[0], hashes[1], catalog

        // Both container 1 and pinned hashes[1] remain readable
        let mut buf = [0u8; 64];
        assert_eq!(store.read_object(hashes[0], &mut buf).unwrap(), 64);
        assert_eq!(store.read_object(hashes[1], &mut buf).unwrap(), 64);
        assert_eq!(
            store.read_object(hashes[2], &mut buf),
            Err(StoreFault::MissingChunk(hashes[2]))
        );

        // Unpin hashes[1] and remove container 1 -> GC reclaims everything!
        store.unpin_root(hashes[1]).unwrap();
        store.remove_root(RootId::new(1)).unwrap();
        store.commit().unwrap();
        let gc2 = store.collect_garbage().unwrap();
        assert_eq!(gc2.reclaimed_blocks(), 3);
        assert_eq!(store.stats().log_used(), 0);
    }

    #[test]
    fn crash_injection_mid_commit_torn_superblock_and_mid_gc_preserve_committed_state() {
        let disk =
            CrashInjectedDevice::<_, 32>::new(FakeRamDisk::<32>::new(), CrashPolicy::Healthy);
        let mut store = LogStore::<_, 30, 32>::format(disk, 4).unwrap();

        let v1 = store.put_object(b"durable-state-v1").unwrap();
        store.set_root(RootId::new(7), v1).unwrap();
        store.commit().unwrap();

        // 1. Crash with torn write on the superblock flip (2 data chunks + 1 superblock = write #3)
        let v2 = store.put_object(b"interrupted-state-v2").unwrap();
        store.set_root(RootId::new(7), v2).unwrap();
        store.device_mut().arm(CrashPolicy::FailOnWrite {
            write_number: 3,
            torn_bytes: 120,
        });
        assert_eq!(
            store.commit(),
            Err(StoreFault::Superblock(SuperblockFault::Device(
                DeviceFault::PowerLoss
            )))
        );

        // Power cycle and remount -> v1 is 100% intact, torn v2 superblock ignored!
        let mut disk = store.into_device();
        disk.power_cycle();
        let mut recovered = LogStore::<_, 30, 32>::mount(disk).unwrap();
        assert_eq!(recovered.resolve_root(RootId::new(7)), Some(v1));
        let mut out = [0u8; 64];
        let n = recovered.read_object(v1, &mut out).unwrap();
        assert_eq!(&out[..n], b"durable-state-v1");

        // 2. Crash on flush #1 during GC compaction -> pre-GC state remains 100% intact!
        let dead = recovered.put_object(b"dead-chunk-to-reclaim").unwrap();
        recovered.commit().unwrap();
        assert_ne!(dead, v1);

        recovered
            .device_mut()
            .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
        assert!(recovered.collect_garbage().is_err());

        let mut disk = recovered.into_device();
        disk.power_cycle();
        let mut after_gc_crash = LogStore::<_, 30, 32>::mount(disk).unwrap();
        assert_eq!(after_gc_crash.resolve_root(RootId::new(7)), Some(v1));
        let n2 = after_gc_crash.read_object(v1, &mut out).unwrap();
        assert_eq!(&out[..n2], b"durable-state-v1");

        // Running GC after power restoration succeeds cleanly
        let report = after_gc_crash.collect_garbage().unwrap();
        assert_eq!(report.reclaimed_blocks(), 1);
    }

    #[test]
    fn merkle_exact_fanout_boundaries_empty_object_and_live_bitrot_detection() {
        let mut disk = FakeRamDisk::<96>::new();
        let mut store = LogStore::<_, 94, 40>::format(&mut disk, 6).unwrap();

        // Empty object (0 bytes)
        let empty_root = store.put_object(b"").unwrap();

        // Exact fanout boundary: 14 * 472 = 6608 bytes (depth 1, single full branch)
        const EXACT_FANOUT_BYTES: usize = BRANCH_FANOUT * MAX_LEAF_PAYLOAD;
        let mut exact = [0u8; EXACT_FANOUT_BYTES];
        for (i, b) in exact.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(13);
        }
        let exact_root = store.put_object(&exact).unwrap();

        // Fanout + 1 byte: 6609 bytes (depth 2, uneven rightmost leaf)
        let mut plus_one = [0u8; EXACT_FANOUT_BYTES + 1];
        plus_one[..EXACT_FANOUT_BYTES].copy_from_slice(&exact);
        plus_one[EXACT_FANOUT_BYTES] = 0xfe;
        let plus_one_root = store.put_object(&plus_one).unwrap();

        store.set_root(RootId::new(1), empty_root).unwrap();
        store.set_root(RootId::new(2), exact_root).unwrap();
        store.set_root(RootId::new(3), plus_one_root).unwrap();
        store.commit().unwrap();

        let mut buf = [0u8; EXACT_FANOUT_BYTES + 1];
        assert_eq!(store.read_object(empty_root, &mut buf).unwrap(), 0);
        assert_eq!(
            store.read_object(exact_root, &mut buf).unwrap(),
            EXACT_FANOUT_BYTES
        );
        assert_eq!(&buf[..EXACT_FANOUT_BYTES], &exact);
        assert_eq!(
            store.read_object(plus_one_root, &mut buf).unwrap(),
            EXACT_FANOUT_BYTES + 1
        );
        assert_eq!(&buf, &plus_one);

        // Corrupt a single byte in the first log block (empty_root leaf) -> live bitrot caught!
        store
            .device_mut()
            .corrupt_byte(LOG_START_BLOCK, 12)
            .unwrap();
        assert_eq!(
            store.read_object(empty_root, &mut buf),
            Err(StoreFault::Chunk(ChunkFault::HashMismatch))
        );
    }

    #[test]
    fn full_batch_cap_with_catalog_update_commits_without_batch_full() {
        let mut disk = FakeRamDisk::<16>::new();
        // BATCH_CAP = 2: stage 2 unique data chunks + bind root -> commit still succeeds!
        let mut store = LogStore::<_, 14, 2>::format(&mut disk, 4).unwrap();
        let h1 = store.put_object(b"first").unwrap();
        let h2 = store.put_object(b"second").unwrap();
        assert_eq!(store.put_object(b"third"), Err(StoreFault::BatchFull));

        store.set_root(RootId::new(1), h1).unwrap();
        store.set_root(RootId::new(2), h2).unwrap();
        let receipt = store.commit().unwrap();
        assert_eq!(receipt.chunks_written(), 3); // 2 data chunks + 1 catalog chunk
        assert!(receipt.superblock_flipped());
    }

    #[test]
    fn multi_chunk_root_catalog_persists_remounts_and_survives_gc() {
        let mut disk = FakeRamDisk::<128>::new();
        let mut store = LogStore::<_, 126, 32, 4, 32>::format(&mut disk, 8).unwrap();
        let mut hashes = [ContentHash::ZERO; 20];
        for (i, slot) in hashes.iter_mut().enumerate() {
            let payload = [b'A' + (i as u8); 12];
            let h = store.put_object(&payload).unwrap();
            store.pin_root(h).unwrap();
            *slot = h;
        }
        // 20 pins * 32 bytes = 644 bytes > 472-byte single ChunkKind::Catalog payload!
        store.commit().unwrap();

        // Write an unpinned garbage chunk, commit, then run GC -> multi-chunk catalog & all 20
        // pinned objects must survive intact across GC and cold remount!
        let _garbage = store.put_object(b"ephemeral-garbage").unwrap();
        store.commit().unwrap();
        let gc = store.collect_garbage().unwrap();
        assert!(gc.reclaimed_blocks() >= 1);

        let mut remounted = LogStore::<_, 126, 32, 4, 32>::mount(&mut disk).unwrap();
        let mut out = [0u8; 32];
        for (i, &h) in hashes.iter().enumerate() {
            let n = remounted.read_object(h, &mut out).unwrap();
            assert_eq!(&out[..n], &[b'A' + (i as u8); 12]);
        }
    }

    #[test]
    fn linked_object_anchors_many_children_without_pins_and_gc_reclaims_unlinked() {
        let mut disk = FakeRamDisk::<128>::new();
        // Zero pins needed (MAX_PINS = 2): 25 blobs anchored solely via one RootId + RefNode tree!
        let mut store = LogStore::<_, 126, 64, 4, 2>::format(&mut disk, 8).unwrap();
        let mut blobs = [ContentHash::ZERO; 25];
        for (i, slot) in blobs.iter_mut().enumerate() {
            let payload = [b'a' + (i as u8); 16];
            *slot = store.put_object(&payload).unwrap();
        }
        let manifest_root = store.put_linked_object(b"manifest-v1", &blobs).unwrap();
        store.set_root(RootId::new(9), manifest_root).unwrap();
        store.commit().unwrap();

        // Reading manifest_root transparently returns the payload bytes.
        let mut out = [0u8; 32];
        let n = store.read_object(manifest_root, &mut out).unwrap();
        assert_eq!(&out[..n], b"manifest-v1");

        // GC retains all 25 blobs even with zero pins!
        let gc0 = store.collect_garbage().unwrap();
        assert_eq!(gc0.reclaimed_blocks(), 0);

        // Replace root referencing only the first 15 blobs -> GC reclaims the 10 dropped blobs!
        let manifest_v2 = store
            .put_linked_object(b"manifest-v2", &blobs[..15])
            .unwrap();
        store.set_root(RootId::new(9), manifest_v2).unwrap();
        store.commit().unwrap();
        let gc1 = store.collect_garbage().unwrap();
        assert!(gc1.reclaimed_blocks() >= 10);

        // Cold remount verifies manifest-v2 and all 15 retained blobs survived intact.
        let mut remounted = LogStore::<_, 126, 64, 4, 2>::mount(&mut disk).unwrap();
        let root_after = remounted.resolve_root(RootId::new(9)).unwrap();
        let n2 = remounted.read_object(root_after, &mut out).unwrap();
        assert_eq!(&out[..n2], b"manifest-v2");
        for (i, &h) in blobs[..15].iter().enumerate() {
            let len = remounted.read_object(h, &mut out).unwrap();
            assert_eq!(&out[..len], &[b'a' + (i as u8); 16]);
        }
    }
}
