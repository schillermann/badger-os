//! # `badger-store`
//!
//! Hardware-blind, pure `no_std`, `#![forbid(unsafe_code)]`, zero-heap copy-on-write Merkle log
//! store for Badger OS:
//! - Minimal [`BlockDevice`] contract with composable decorators ([`CountedDevice`],
//!   [`ReadOnlyDevice`], [`CrashInjectedDevice`]) and deterministic [`FakeRamDisk`].
//! - Append-only content-hashed SHA-256 chunks (`Leaf` / `Branch` / `Catalog`) forming
//!   cryptographically verified Merkle trees with automatic deduplication.
//! - Checksummed A/B superblock root-pointer commits at fixed offsets (`BlockId(0)` / `BlockId(1)`)
//!   with `pending` / `confirmed` / `previous` system roots for crash-safe OS updates.
//! - Explicit root pinning, fixed free-space reserve, crash-safe incremental copy-forward garbage
//!   collection, and flash-wear-friendly RAM-batched group commits.

#![no_std]
#![forbid(unsafe_code)]

pub mod catalog;
pub mod chunk;
pub mod device;
pub mod hash;
pub mod store;
pub mod superblock;

pub use catalog::{CatalogFault, RootCatalog, RootId, DEFAULT_MAX_PINS, DEFAULT_MAX_ROOTS};
pub use chunk::{ChunkBlock, ChunkFault, ChunkKind, BRANCH_FANOUT, MAX_LEAF_PAYLOAD};
pub use device::{
    BlockDevice, BlockId, CountedDevice, CrashInjectedDevice, CrashPolicy, DeviceFault,
    FakeRamDisk, ReadOnlyDevice, BLOCK_SIZE,
};
pub use hash::{ContentHash, Sha256, HASH_LEN};
pub use store::{
    CommitReceipt, CountedStore, GcReport, LogStore, ObjectStore, SharedObjectStore, StoreFault,
    StoreStats, DEFAULT_BATCH_CAP, MAX_TREE_DEPTH,
};
pub use superblock::{
    BootSlotState, BootTarget, LogCursor, Superblock, SuperblockFault, SuperblockPair,
    SuperblockSlot, SystemRoots, LOG_START_BLOCK, MIN_RESERVE_BLOCKS, SUPERBLOCK_A_BLOCK,
    SUPERBLOCK_B_BLOCK,
};
