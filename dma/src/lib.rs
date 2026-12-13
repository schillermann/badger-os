//! # `badger-dma`
//!
//! Pure `no_std`, `#![forbid(unsafe_code)]` DMA buffer, typestate, and descriptor ring crate for
//! Badger OS user-space drivers.
//!
//! Provides:
//! - Hardware cache-line (`64`-byte [`CacheLineBuf`]) and 4 KiB page-aligned ([`DmaPage`])
//!   [`DmaStorage`] backing types that prevent false sharing on non-coherent ARM boards.
//! - Compile-time linear typestate transitions (`DmaBuf` ↔ `InFlightDma` → `QuarantinedDma`)
//!   bound to [`badger_abi::ExclusivePage`], eliminating CPU/DMA aliasing and zombie-DMA reuse
//!   in `#![forbid(unsafe_code)]` drivers.
//! - Minimal [`DmaChannel`] and [`CacheCoherency`] contracts with composable Elegant Objects
//!   decorators ([`ValidatedDma`], [`SealedDma`], [`CappedDma`], [`CoherentDma`], [`CountedDma`],
//!   [`TracedDma`], [`SafeDma`]) and deterministic fail-fast fakes ([`FakeDma`], [`FakeCache`]).
//! - Heap-free typestate descriptor ring ([`DmaRing`]) for zero-copy bus-master and SoC DMA drivers.

#![no_std]
#![forbid(unsafe_code)]

pub mod buffer;
pub mod channel;
pub mod coherency;
pub mod ring;
pub mod storage;
pub mod types;

pub use buffer::{
    CompletedDma, DmaBuf, InFlightDma, InFlightFault, PollOutcome, QuarantinedDma, SubmitFault,
};
pub use channel::{
    CappedDma, CoherentDma, CountedDma, DmaChannel, DmaRingTrace, DmaStats, DmaTraceEvent,
    DmaTraceSink, FakeDma, SafeDma, SealedDma, TracedDma, ValidatedDma,
};
pub use coherency::{CacheAction, CacheCoherency, CacheEvent, CoherentCache, FakeCache};
pub use ring::{CompletedSlot, DmaRing, RingIndex, RingOccupancy, RingPushFault, SlotPoll};
pub use storage::{CacheLineBuf, DmaPage, DmaStorage};
pub use types::{
    DeviceResetProof, DmaAddress, DmaDirection, DmaFault, DmaRange, DmaRequest, DmaTicket,
    TransferProgress, CACHE_LINE_SIZE, PAGE_SIZE,
};
