use core::fmt;

use crate::capabilities::DriverAdmissionPolicy;
use crate::captable::{DmaCap, DmaStreamId};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{
    CapSlot, CapTransfer, DomainId, FrameAddress, IpcStatus, IpcVerb, SyscallPayload,
};
use crate::iommu::{DmaAccess, IoVirtualPage, IommuFault, IommuMapping};
use crate::platform::{KernelIntent, Platform, PlatformFault};
use crate::process::{
    ProcessCapOp, ProcessCapOutcome, ProcessDma, ProcessFault, ProcessSpace, ProcessStep,
};
use crate::schedule::ScheduleDecision;

/// Hardware cache-line alignment granule (`64` bytes) required for DMA transfer start offsets.
pub const DMA_CACHE_LINE_BYTES: u16 = 64;

/// Maximum SoC DMA requests amortized in a single [`SocDmaBatch`] submission.
pub const MAX_SOC_DMA_BATCH: usize = 8;

/// Maximum unique IOMMU streams purged for a single domain upon crash or termination.
pub const MAX_PURGED_IOMMU_STREAMS: usize = 16;

/// Direction of a controlled DMA transfer between RAM and a hardware peripheral.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DmaDirection {
    /// CPU wrote payload into RAM; DMA engine reads RAM and writes peripheral (`Memory -> Device`).
    ToDevice,
    /// Peripheral produces payload; DMA engine writes RAM (`Device -> Memory`).
    FromDevice,
    /// Bidirectional DMA access (`Memory <-> Device`).
    Bidirectional,
}

impl DmaDirection {
    /// Encodes this direction into its 8-bit ABI representation.
    #[must_use]
    pub const fn to_abi_byte(self) -> u8 {
        match self {
            Self::ToDevice => 1,
            Self::FromDevice => 2,
            Self::Bidirectional => 3,
        }
    }

    /// Decodes an 8-bit ABI byte into a [`DmaDirection`], returning `None` for unknown codes.
    #[must_use]
    pub const fn from_abi_byte(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::ToDevice),
            2 => Some(Self::FromDevice),
            3 => Some(Self::Bidirectional),
            _ => None,
        }
    }

    /// Returns the minimum [`DmaAccess`] permission required on an IOMMU mapping for this direction.
    #[must_use]
    pub const fn required_access(self) -> DmaAccess {
        match self {
            Self::ToDevice => DmaAccess::DeviceReadOnly,
            Self::FromDevice => DmaAccess::DeviceWriteOnly,
            Self::Bidirectional => DmaAccess::DeviceReadWrite,
        }
    }
}

impl fmt::Display for DmaDirection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ToDevice => f.write_str("to-device"),
            Self::FromDevice => f.write_str("from-device"),
            Self::Bidirectional => f.write_str("bidirectional"),
        }
    }
}

/// Validated byte sub-range `[offset .. offset + len)` within a single 4 KiB DMA page.
///
/// Enforces:
/// - `len > 0` (non-empty transfer)
/// - `offset % 64 == 0` (cache-line-aligned start to prevent non-coherent false sharing)
/// - `offset + len <= 4096` (strictly within the owned 4 KiB physical frame)
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaByteRange {
    offset: u16,
    len: u16,
}

impl DmaByteRange {
    /// Constructs a validated [`DmaByteRange`] if `len > 0`, `offset` is 64-byte aligned,
    /// and `offset + len <= 4096`.
    #[must_use]
    pub const fn new(offset: u16, len: u16) -> Option<Self> {
        if len == 0 || !offset.is_multiple_of(DMA_CACHE_LINE_BYTES) {
            return None;
        }
        let Some(end) = offset.checked_add(len) else {
            return None;
        };
        if (end as u64) > FrameAddress::SIZE {
            return None;
        }
        Some(Self { offset, len })
    }

    /// Secondary constructor covering an entire 4 KiB physical page (`0..4096`).
    #[must_use]
    pub const fn whole_page() -> Self {
        Self {
            offset: 0,
            len: FrameAddress::SIZE as u16,
        }
    }

    /// Returns the 64-byte-aligned byte offset inside the 4 KiB page.
    #[must_use]
    pub const fn offset(self) -> u16 {
        self.offset
    }

    /// Returns the non-zero byte length of the DMA transfer.
    #[must_use]
    pub const fn len(self) -> u16 {
        self.len
    }

    /// Always returns `false` because [`DmaByteRange::new`] rejects zero-length ranges.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }
}

impl fmt::Display for DmaByteRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}..+{})", self.offset, self.len)
    }
}

/// User-space submission request for a central SoC DMA controller (`docs/ARCHITECTURE.md` §6.2).
///
/// Passes capability handles (`dma_slot`, `page_slot`) rather than raw physical RAM addresses;
/// the kernel validates ownership in `CapTable` before programming physical addresses into silicon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocDmaRequest {
    dma_slot: CapSlot,
    page_slot: CapSlot,
    range: DmaByteRange,
    direction: DmaDirection,
    peripheral_addr: u64,
}

impl SocDmaRequest {
    /// Primary code-free constructor binding handles, byte range, direction, and peripheral FIFO address.
    #[must_use]
    pub const fn new(
        dma_slot: CapSlot,
        page_slot: CapSlot,
        range: DmaByteRange,
        direction: DmaDirection,
        peripheral_addr: u64,
    ) -> Self {
        Self {
            dma_slot,
            page_slot,
            range,
            direction,
            peripheral_addr,
        }
    }

    /// Returns the caller's [`DmaCap`] slot.
    #[must_use]
    pub const fn dma_slot(self) -> CapSlot {
        self.dma_slot
    }

    /// Returns the caller's `Exclusive` [`crate::PageCap`] slot.
    #[must_use]
    pub const fn page_slot(self) -> CapSlot {
        self.page_slot
    }

    /// Returns the validated intra-page [`DmaByteRange`].
    #[must_use]
    pub const fn range(self) -> DmaByteRange {
        self.range
    }

    /// Returns the [`DmaDirection`].
    #[must_use]
    pub const fn direction(self) -> DmaDirection {
        self.direction
    }

    /// Returns the target peripheral FIFO/register address on the SoC bus.
    #[must_use]
    pub const fn peripheral_addr(self) -> u64 {
        self.peripheral_addr
    }
}

impl fmt::Display for SocDmaRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "soc_dma_req(dma={}, page={}, {}, {}, periph={:#x})",
            self.dma_slot.index(),
            self.page_slot.index(),
            self.range,
            self.direction,
            self.peripheral_addr
        )
    }
}

/// Fixed-capacity `no_std` batch of [`SocDmaRequest`]s amortizing syscall overhead for
/// central SoC DMA controllers (`docs/ARCHITECTURE.md` §6.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocDmaBatch {
    requests: [SocDmaRequest; MAX_SOC_DMA_BATCH],
    len: usize,
}

impl SocDmaBatch {
    const PLACEHOLDER: SocDmaRequest = SocDmaRequest::new(
        CapSlot::new(0),
        CapSlot::new(0),
        DmaByteRange::whole_page(),
        DmaDirection::ToDevice,
        0,
    );

    const fn from_parts(requests: [SocDmaRequest; MAX_SOC_DMA_BATCH], len: usize) -> Self {
        Self { requests, len }
    }

    /// Secondary code-free constructor creating an empty submission batch.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([Self::PLACEHOLDER; MAX_SOC_DMA_BATCH], 0)
    }

    /// Appends `request` to the batch, failing with [`DmaControlFault::BatchFull`] at capacity.
    pub fn push(&mut self, request: SocDmaRequest) -> Result<(), DmaControlFault> {
        if self.len >= MAX_SOC_DMA_BATCH {
            return Err(DmaControlFault::BatchFull);
        }
        self.requests[self.len] = request;
        self.len += 1;
        Ok(())
    }

    /// Returns the slice of queued [`SocDmaRequest`]s.
    #[must_use]
    pub fn requests(&self) -> &[SocDmaRequest] {
        &self.requests[..self.len]
    }

    /// Returns the number of queued requests.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no requests are queued.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for SocDmaBatch {
    fn default() -> Self {
        Self::new()
    }
}

/// Kernel-validated physical SoC DMA transfer programmed into the Platform/Adapter engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocDmaTransfer {
    stream: DmaStreamId,
    frame: FrameAddress,
    range: DmaByteRange,
    direction: DmaDirection,
    peripheral_addr: u64,
}

impl SocDmaTransfer {
    /// Primary code-free constructor binding verified physical transfer parameters.
    #[must_use]
    pub const fn new(
        stream: DmaStreamId,
        frame: FrameAddress,
        range: DmaByteRange,
        direction: DmaDirection,
        peripheral_addr: u64,
    ) -> Self {
        Self {
            stream,
            frame,
            range,
            direction,
            peripheral_addr,
        }
    }

    /// Returns the hardware [`DmaStreamId`] channel.
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the verified 4 KiB physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }

    /// Returns the validated intra-page [`DmaByteRange`].
    #[must_use]
    pub const fn range(self) -> DmaByteRange {
        self.range
    }

    /// Returns the exact physical start address (`frame.raw() + range.offset()`).
    #[must_use]
    pub const fn phys_addr(self) -> u64 {
        self.frame.raw() + self.range.offset() as u64
    }

    /// Returns the [`DmaDirection`].
    #[must_use]
    pub const fn direction(self) -> DmaDirection {
        self.direction
    }

    /// Returns the peripheral FIFO/register bus address.
    #[must_use]
    pub const fn peripheral_addr(self) -> u64 {
        self.peripheral_addr
    }
}

impl fmt::Display for SocDmaTransfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "soc_dma(stream={}, phys={:#x}, len={}, {}, periph={:#x})",
            self.stream.raw(),
            self.phys_addr(),
            self.range.len(),
            self.direction,
            self.peripheral_addr
        )
    }
}

/// Confirmation receipt returned when a SoC DMA transfer is validated and submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocDmaReceipt {
    stream: DmaStreamId,
    frame: FrameAddress,
    range: DmaByteRange,
    direction: DmaDirection,
}

impl SocDmaReceipt {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        stream: DmaStreamId,
        frame: FrameAddress,
        range: DmaByteRange,
        direction: DmaDirection,
    ) -> Self {
        Self {
            stream,
            frame,
            range,
            direction,
        }
    }

    /// Returns the submitted [`DmaStreamId`].
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the pinned physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }

    /// Returns the validated [`DmaByteRange`].
    #[must_use]
    pub const fn range(self) -> DmaByteRange {
        self.range
    }

    /// Returns the [`DmaDirection`].
    #[must_use]
    pub const fn direction(self) -> DmaDirection {
        self.direction
    }
}

/// Fixed-capacity `no_std` batch of [`SocDmaReceipt`]s returned by [`DmaPortal::submit_soc_dma_batch`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SocDmaBatchReceipt {
    receipts: [SocDmaReceipt; MAX_SOC_DMA_BATCH],
    len: usize,
}

impl SocDmaBatchReceipt {
    const PLACEHOLDER: SocDmaReceipt = SocDmaReceipt::new(
        DmaStreamId::new(0),
        FrameAddress::from_frame_index(0),
        DmaByteRange::whole_page(),
        DmaDirection::ToDevice,
    );

    const fn from_parts(receipts: [SocDmaReceipt; MAX_SOC_DMA_BATCH], len: usize) -> Self {
        Self { receipts, len }
    }

    /// Secondary code-free constructor creating an empty receipt batch.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([Self::PLACEHOLDER; MAX_SOC_DMA_BATCH], 0)
    }

    fn push(&mut self, receipt: SocDmaReceipt) {
        assert!(
            self.len < MAX_SOC_DMA_BATCH,
            "SocDmaBatchReceipt capacity invariant violated"
        );
        self.receipts[self.len] = receipt;
        self.len += 1;
    }

    /// Returns the slice of submitted [`SocDmaReceipt`]s.
    #[must_use]
    pub fn receipts(&self) -> &[SocDmaReceipt] {
        &self.receipts[..self.len]
    }

    /// Returns the number of receipts in this batch.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for SocDmaBatchReceipt {
    fn default() -> Self {
        Self::new()
    }
}

/// User-space request to map an owned `Exclusive` `PageCap` into a hardware IOMMU/SMMU stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IommuMapRequest {
    dma_slot: CapSlot,
    page_slot: CapSlot,
    iova: IoVirtualPage,
    access: DmaAccess,
}

impl IommuMapRequest {
    /// Primary code-free constructor binding handles, device IOVA, and access permissions.
    #[must_use]
    pub const fn new(
        dma_slot: CapSlot,
        page_slot: CapSlot,
        iova: IoVirtualPage,
        access: DmaAccess,
    ) -> Self {
        Self {
            dma_slot,
            page_slot,
            iova,
            access,
        }
    }

    /// Returns the caller's [`DmaCap`] slot.
    #[must_use]
    pub const fn dma_slot(self) -> CapSlot {
        self.dma_slot
    }

    /// Returns the caller's `Exclusive` [`crate::PageCap`] slot.
    #[must_use]
    pub const fn page_slot(self) -> CapSlot {
        self.page_slot
    }

    /// Returns the requested 4 KiB device [`IoVirtualPage`].
    #[must_use]
    pub const fn iova(self) -> IoVirtualPage {
        self.iova
    }

    /// Returns the requested [`DmaAccess`] permission.
    #[must_use]
    pub const fn access(self) -> DmaAccess {
        self.access
    }
}

/// Failure reason returned by a hardware [`SocDmaEngine`] implementation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaEngineFault {
    /// Hardware board has no central SoC DMA engine attached.
    NotPresent,
    /// Target [`DmaStreamId`] exceeds [`BoundedSocDmaEngine`]'s channel count.
    StreamOutOfRange,
    /// In-flight hardware descriptor queue is full.
    QueueFull,
    /// Target `(stream, frame)` transfer is not currently active in the engine.
    TransferNotFound,
    /// Engine has been sealed against new submissions by [`SealedSocDmaEngine`].
    Sealed,
    /// Active transfer count reached [`CappedSocDmaEngine`]'s ceiling.
    QuotaExceeded,
}

impl fmt::Display for DmaEngineFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPresent => f.write_str("central SoC DMA engine not present"),
            Self::StreamOutOfRange => f.write_str("DMA stream ID out of SoC engine range"),
            Self::QueueFull => f.write_str("SoC DMA engine descriptor queue full"),
            Self::TransferNotFound => f.write_str("SoC DMA transfer not found"),
            Self::Sealed => f.write_str("SoC DMA engine is sealed against new submissions"),
            Self::QuotaExceeded => f.write_str("SoC DMA engine active transfer quota exceeded"),
        }
    }
}

/// Hardware-blind central SoC DMA engine contract (`docs/ARCHITECTURE.md` §6.2).
///
/// Strictly 3 methods (`< 5` per *Elegant Objects* §3.1) and composable with
/// [`BoundedSocDmaEngine`], [`CappedSocDmaEngine`], [`SealedSocDmaEngine`],
/// [`CountedSocDmaEngine`], [`TracedSocDmaEngine`], and [`SafeSocDmaEngine`].
pub trait SocDmaEngine {
    /// Programs a kernel-validated [`SocDmaTransfer`] into hardware channel `transfer.stream()`.
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault>;

    /// Marks the active transfer targeting `(stream, frame)` as completed and retires its descriptor.
    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault>;

    /// Halts/resets hardware channel `stream` and aborts all active descriptors, returning the aborted count.
    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault>;
}

impl<E: SocDmaEngine + ?Sized> SocDmaEngine for &mut E {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        (**self).submit(transfer)
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        (**self).complete(stream, frame)
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        (**self).quiesce(stream)
    }
}

/// Honest zero-sized [`SocDmaEngine`] for targets without a central SoC DMA controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbsentSocDmaEngine;

impl AbsentSocDmaEngine {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl SocDmaEngine for AbsentSocDmaEngine {
    fn submit(&mut self, _transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        Err(DmaEngineFault::NotPresent)
    }

    fn complete(
        &mut self,
        _stream: DmaStreamId,
        _frame: FrameAddress,
    ) -> Result<(), DmaEngineFault> {
        Err(DmaEngineFault::NotPresent)
    }

    fn quiesce(&mut self, _stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        Err(DmaEngineFault::NotPresent)
    }
}

/// [`SocDmaEngine`] decorator enforcing `stream.raw() < max_streams`.
pub struct BoundedSocDmaEngine<E> {
    max_streams: u16,
    origin: E,
}

impl<E> BoundedSocDmaEngine<E> {
    /// Primary code-free constructor binding `max_streams` and `origin`.
    #[must_use]
    pub const fn new(max_streams: u16, origin: E) -> Self {
        Self {
            max_streams,
            origin,
        }
    }

    const fn check_stream(&self, stream: DmaStreamId) -> Result<(), DmaEngineFault> {
        if stream.raw() < self.max_streams {
            Ok(())
        } else {
            Err(DmaEngineFault::StreamOutOfRange)
        }
    }
}

impl<E: SocDmaEngine> SocDmaEngine for BoundedSocDmaEngine<E> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        self.check_stream(transfer.stream())?;
        self.origin.submit(transfer)
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        self.check_stream(stream)?;
        self.origin.complete(stream, frame)
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        self.check_stream(stream)?;
        self.origin.quiesce(stream)
    }
}

/// [`SocDmaEngine`] decorator bounding simultaneous in-flight SoC DMA transfers.
pub struct CappedSocDmaEngine<E> {
    in_flight: usize,
    limit: usize,
    origin: E,
}

impl<E> CappedSocDmaEngine<E> {
    /// Primary code-free constructor binding `in_flight`, `limit`, and `origin`.
    #[must_use]
    pub const fn with_in_flight(in_flight: usize, limit: usize, origin: E) -> Self {
        Self {
            in_flight,
            limit,
            origin,
        }
    }

    /// Secondary code-free constructor starting with zero active transfers.
    #[must_use]
    pub const fn new(limit: usize, origin: E) -> Self {
        Self::with_in_flight(0, limit, origin)
    }
}

impl<E: SocDmaEngine> SocDmaEngine for CappedSocDmaEngine<E> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        if self.in_flight >= self.limit {
            return Err(DmaEngineFault::QuotaExceeded);
        }
        self.origin.submit(transfer)?;
        self.in_flight += 1;
        Ok(())
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        self.origin.complete(stream, frame)?;
        self.in_flight = self.in_flight.saturating_sub(1);
        Ok(())
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        let aborted = self.origin.quiesce(stream)?;
        self.in_flight = self.in_flight.saturating_sub(aborted);
        Ok(aborted)
    }
}

/// [`SocDmaEngine`] decorator blocking new `submit` calls while still allowing `complete` and `quiesce`.
pub struct SealedSocDmaEngine<E> {
    origin: E,
}

impl<E> SealedSocDmaEngine<E> {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(origin: E) -> Self {
        Self { origin }
    }
}

impl<E: SocDmaEngine> SocDmaEngine for SealedSocDmaEngine<E> {
    fn submit(&mut self, _transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        Err(DmaEngineFault::Sealed)
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        self.origin.complete(stream, frame)
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        self.origin.quiesce(stream)
    }
}

/// Telemetry counters accumulated by [`CountedSocDmaEngine`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SocDmaCounts {
    submitted: usize,
    completed: usize,
    quiesced_streams: usize,
    aborted_transfers: usize,
    faulted: usize,
}

impl SocDmaCounts {
    /// Primary code-free constructor with zeroed counters.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            submitted: 0,
            completed: 0,
            quiesced_streams: 0,
            aborted_transfers: 0,
            faulted: 0,
        }
    }

    /// Total transfers submitted successfully.
    #[must_use]
    pub const fn submitted(self) -> usize {
        self.submitted
    }

    /// Total transfers completed cleanly.
    #[must_use]
    pub const fn completed(self) -> usize {
        self.completed
    }

    /// Total `quiesce` invocations that succeeded.
    #[must_use]
    pub const fn quiesced_streams(self) -> usize {
        self.quiesced_streams
    }

    /// Total in-flight transfers aborted by `quiesce`.
    #[must_use]
    pub const fn aborted_transfers(self) -> usize {
        self.aborted_transfers
    }

    /// Total failed operations.
    #[must_use]
    pub const fn faulted(self) -> usize {
        self.faulted
    }
}

/// [`SocDmaEngine`] telemetry decorator accumulating counts into [`SocDmaCounts`].
pub struct CountedSocDmaEngine<'a, E> {
    counts: &'a mut SocDmaCounts,
    origin: E,
}

impl<'a, E> CountedSocDmaEngine<'a, E> {
    /// Primary code-free constructor binding `counts` and `origin`.
    pub const fn new(counts: &'a mut SocDmaCounts, origin: E) -> Self {
        Self { counts, origin }
    }
}

impl<E: SocDmaEngine> SocDmaEngine for CountedSocDmaEngine<'_, E> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        let res = self.origin.submit(transfer);
        if res.is_ok() {
            self.counts.submitted += 1;
        } else {
            self.counts.faulted += 1;
        }
        res
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        let res = self.origin.complete(stream, frame);
        if res.is_ok() {
            self.counts.completed += 1;
        } else {
            self.counts.faulted += 1;
        }
        res
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        let res = self.origin.quiesce(stream);
        match res {
            Ok(aborted) => {
                self.counts.quiesced_streams += 1;
                self.counts.aborted_transfers += aborted;
            }
            Err(_) => self.counts.faulted += 1,
        }
        res
    }
}

/// Diagnostic [`SocDmaEngine`] decorator logging operations onto a [`Console`].
pub struct TracedSocDmaEngine<E, C> {
    origin: E,
    console: C,
}

impl<E, C> TracedSocDmaEngine<E, C> {
    /// Primary code-free constructor binding `origin` and `console`.
    #[must_use]
    pub const fn new(origin: E, console: C) -> Self {
        Self { origin, console }
    }
}

impl<E: SocDmaEngine, C: Console> SocDmaEngine for TracedSocDmaEngine<E, C> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        let res = self.origin.submit(transfer);
        Scribe::new(TaggedConsole::new(&mut self.console, "[SOC-DMA] "))
            .inscribe_line(format_args!("submit {transfer} -> {res:?}"));
        res
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        let res = self.origin.complete(stream, frame);
        Scribe::new(TaggedConsole::new(&mut self.console, "[SOC-DMA] ")).inscribe_line(
            format_args!(
                "complete(stream={}, frame={:#x}) -> {res:?}",
                stream.raw(),
                frame.raw()
            ),
        );
        res
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        let res = self.origin.quiesce(stream);
        Scribe::new(TaggedConsole::new(&mut self.console, "[SOC-DMA] "))
            .inscribe_line(format_args!("quiesce(stream={}) -> {res:?}", stream.raw()));
        res
    }
}

/// Cohesive *Elegant Objects* **Envelope** composing [`BoundedSocDmaEngine`] and [`CappedSocDmaEngine`].
pub struct SafeSocDmaEngine<E> {
    inner: BoundedSocDmaEngine<CappedSocDmaEngine<E>>,
}

impl<E> SafeSocDmaEngine<E> {
    /// Primary code-free constructor binding `max_streams`, `max_in_flight`, and `origin`.
    #[must_use]
    pub const fn new(max_streams: u16, max_in_flight: usize, origin: E) -> Self {
        Self {
            inner: BoundedSocDmaEngine::new(
                max_streams,
                CappedSocDmaEngine::new(max_in_flight, origin),
            ),
        }
    }
}

impl<E: SocDmaEngine> SocDmaEngine for SafeSocDmaEngine<E> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        self.inner.submit(transfer)
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        self.inner.complete(stream, frame)
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        self.inner.quiesce(stream)
    }
}

/// First-class deterministic fake [`SocDmaEngine`] (`FkSocDmaEngine`) for unit tests and simulation.
pub struct FkSocDmaEngine<const MAX_IN_FLIGHT: usize> {
    active: [Option<SocDmaTransfer>; MAX_IN_FLIGHT],
    submitted_total: usize,
    quiesced_total: usize,
}

impl<const MAX_IN_FLIGHT: usize> FkSocDmaEngine<MAX_IN_FLIGHT> {
    /// Primary code-free constructor creating an idle fake SoC DMA engine.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            active: [None; MAX_IN_FLIGHT],
            submitted_total: 0,
            quiesced_total: 0,
        }
    }

    /// Returns the number of currently active in-flight transfers.
    #[must_use]
    pub fn in_flight_count(&self) -> usize {
        self.active.iter().filter(|e| e.is_some()).count()
    }

    /// Looks up an active transfer for `(stream, frame)`.
    #[must_use]
    pub fn active_transfer(
        &self,
        stream: DmaStreamId,
        frame: FrameAddress,
    ) -> Option<SocDmaTransfer> {
        self.active
            .iter()
            .flatten()
            .copied()
            .find(|t| t.stream() == stream && t.frame() == frame)
    }

    /// Returns the total number of transfers ever accepted by `submit`.
    #[must_use]
    pub const fn submitted_total(&self) -> usize {
        self.submitted_total
    }

    /// Returns the total number of `quiesce` calls handled.
    #[must_use]
    pub const fn quiesced_total(&self) -> usize {
        self.quiesced_total
    }
}

impl<const MAX_IN_FLIGHT: usize> Default for FkSocDmaEngine<MAX_IN_FLIGHT> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_IN_FLIGHT: usize> SocDmaEngine for FkSocDmaEngine<MAX_IN_FLIGHT> {
    fn submit(&mut self, transfer: SocDmaTransfer) -> Result<(), DmaEngineFault> {
        let free = self
            .active
            .iter()
            .position(Option::is_none)
            .ok_or(DmaEngineFault::QueueFull)?;
        self.active[free] = Some(transfer);
        self.submitted_total += 1;
        Ok(())
    }

    fn complete(&mut self, stream: DmaStreamId, frame: FrameAddress) -> Result<(), DmaEngineFault> {
        let slot = self
            .active
            .iter()
            .position(
                |entry| matches!(entry, Some(t) if t.stream() == stream && t.frame() == frame),
            )
            .ok_or(DmaEngineFault::TransferNotFound)?;
        self.active[slot] = None;
        Ok(())
    }

    fn quiesce(&mut self, stream: DmaStreamId) -> Result<usize, DmaEngineFault> {
        let mut aborted = 0usize;
        for slot in &mut self.active {
            if matches!(slot, Some(t) if t.stream() == stream) {
                *slot = None;
                aborted += 1;
            }
        }
        self.quiesced_total += 1;
        Ok(aborted)
    }
}

/// Failure reason returned by [`DmaPortal`] or [`DmaMapLedger`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaControlFault {
    /// Underlying [`ProcessSpace`] / [`ProcessDma`] rejected capability, ownership, or ceiling.
    Process(ProcessFault),
    /// Underlying [`Platform`] rejected a DMA or IOMMU intent.
    Platform(PlatformFault),
    /// Hardware [`crate::Iommu`] rejected a device page-table operation.
    Iommu(IommuFault),
    /// Platform reports [`crate::IommuSupport::Absent`]; raw IOMMU mapping is forbidden and
    /// bus-master drivers must comply with `#![forbid(unsafe_code)]` + `badger-dma`.
    IommuAbsent,
    /// Transfer offset/length failed cache-line alignment or 4 KiB page bounds.
    InvalidByteRange,
    /// Submitted [`SocDmaBatch`] contained zero requests.
    EmptyBatch,
    /// [`SocDmaBatch`] reached [`MAX_SOC_DMA_BATCH`] capacity.
    BatchFull,
    /// Active IOMMU mapping ledger is full.
    MappingTableFull,
    /// An IOMMU binding already exists for `(stream, iova)`.
    AlreadyMapped,
    /// No IOMMU binding exists matching `(domain, stream, iova, page_slot)`.
    MappingNotFound,
}

/// Immutable ledger record associating a user driver's IOMMU mapping with its owning domain and slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DomainIommuBinding {
    domain: DomainId,
    stream: DmaStreamId,
    iova: IoVirtualPage,
    page_slot: CapSlot,
    frame: FrameAddress,
}

impl DomainIommuBinding {
    /// Primary code-free constructor.
    #[must_use]
    pub const fn new(
        domain: DomainId,
        stream: DmaStreamId,
        iova: IoVirtualPage,
        page_slot: CapSlot,
        frame: FrameAddress,
    ) -> Self {
        Self {
            domain,
            stream,
            iova,
            page_slot,
            frame,
        }
    }

    /// Owning user [`DomainId`].
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.domain
    }

    /// Target hardware [`DmaStreamId`].
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Mapped device [`IoVirtualPage`].
    #[must_use]
    pub const fn iova(self) -> IoVirtualPage {
        self.iova
    }

    /// Driver's local [`CapSlot`] holding the pinned `Exclusive` `PageCap`.
    #[must_use]
    pub const fn page_slot(self) -> CapSlot {
        self.page_slot
    }

    /// Backing physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }
}

/// Fixed-capacity `no_std` value object listing unique [`DmaStreamId`]s purged from a domain's IOMMU ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PurgedIommuStreams {
    streams: [DmaStreamId; MAX_PURGED_IOMMU_STREAMS],
    len: usize,
}

impl PurgedIommuStreams {
    const fn from_parts(streams: [DmaStreamId; MAX_PURGED_IOMMU_STREAMS], len: usize) -> Self {
        Self { streams, len }
    }

    /// Secondary code-free constructor creating an empty stream list.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([DmaStreamId::new(0); MAX_PURGED_IOMMU_STREAMS], 0)
    }

    fn insert_unique(&mut self, stream: DmaStreamId) {
        if self.streams[..self.len].contains(&stream) {
            return;
        }
        assert!(
            self.len < MAX_PURGED_IOMMU_STREAMS,
            "PurgedIommuStreams capacity invariant violated"
        );
        self.streams[self.len] = stream;
        self.len += 1;
    }

    /// Returns the slice of unique [`DmaStreamId`]s whose IOMMU tables must be purged.
    #[must_use]
    pub fn streams(&self) -> &[DmaStreamId] {
        &self.streams[..self.len]
    }

    /// Returns `true` when no IOMMU streams were bound to the purged domain.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for PurgedIommuStreams {
    fn default() -> Self {
        Self::new()
    }
}

/// Minimal 3-method ledger contract tracking active per-domain IOMMU bindings (`< 5` methods).
pub trait DmaMapLedger {
    /// Records a newly validated [`DomainIommuBinding`], rejecting duplicate `(stream, iova)`.
    fn record(&mut self, binding: DomainIommuBinding) -> Result<(), DmaControlFault>;

    /// Removes and returns the binding matching `(domain, stream, iova, page_slot)`.
    fn remove(
        &mut self,
        domain: DomainId,
        stream: DmaStreamId,
        iova: IoVirtualPage,
        page_slot: CapSlot,
    ) -> Result<DomainIommuBinding, DmaControlFault>;

    /// Purges all IOMMU bindings owned by `domain`, returning unique [`PurgedIommuStreams`].
    fn purge_domain(&mut self, domain: DomainId) -> PurgedIommuStreams;
}

impl<L: DmaMapLedger + ?Sized> DmaMapLedger for &mut L {
    fn record(&mut self, binding: DomainIommuBinding) -> Result<(), DmaControlFault> {
        (**self).record(binding)
    }

    fn remove(
        &mut self,
        domain: DomainId,
        stream: DmaStreamId,
        iova: IoVirtualPage,
        page_slot: CapSlot,
    ) -> Result<DomainIommuBinding, DmaControlFault> {
        (**self).remove(domain, stream, iova, page_slot)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIommuStreams {
        (**self).purge_domain(domain)
    }
}

/// Concrete fixed-capacity `no_std` [`DmaMapLedger`] enforcing unique `(stream, iova)` bindings.
pub struct TableDmaMapLedger<const MAX_BINDINGS: usize> {
    slots: [Option<DomainIommuBinding>; MAX_BINDINGS],
}

impl<const MAX_BINDINGS: usize> TableDmaMapLedger<MAX_BINDINGS> {
    /// Primary code-free constructor creating an empty ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: [None; MAX_BINDINGS],
        }
    }

    /// Returns the number of active IOMMU bindings currently tracked.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }
}

impl<const MAX_BINDINGS: usize> Default for TableDmaMapLedger<MAX_BINDINGS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_BINDINGS: usize> DmaMapLedger for TableDmaMapLedger<MAX_BINDINGS> {
    fn record(&mut self, binding: DomainIommuBinding) -> Result<(), DmaControlFault> {
        if self.slots.iter().flatten().any(|existing| {
            existing.stream() == binding.stream() && existing.iova() == binding.iova()
        }) {
            return Err(DmaControlFault::AlreadyMapped);
        }
        let free = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(DmaControlFault::MappingTableFull)?;
        self.slots[free] = Some(binding);
        Ok(())
    }

    fn remove(
        &mut self,
        domain: DomainId,
        stream: DmaStreamId,
        iova: IoVirtualPage,
        page_slot: CapSlot,
    ) -> Result<DomainIommuBinding, DmaControlFault> {
        let idx = self
            .slots
            .iter()
            .position(|entry| {
                matches!(
                    entry,
                    Some(b)
                        if b.domain() == domain
                            && b.stream() == stream
                            && b.iova() == iova
                            && b.page_slot() == page_slot
                )
            })
            .ok_or(DmaControlFault::MappingNotFound)?;
        let binding = self.slots[idx].take().expect("verified occupied slot");
        Ok(binding)
    }

    fn purge_domain(&mut self, domain: DomainId) -> PurgedIommuStreams {
        let mut purged = PurgedIommuStreams::new();
        for slot in &mut self.slots {
            if let Some(binding) = *slot {
                if binding.domain() == domain {
                    *slot = None;
                    purged.insert_unique(binding.stream());
                }
            }
        }
        purged
    }
}

/// Cohesive kernel portal mediating controlled SoC DMA submissions and IOMMU/SMMU page-table
/// isolation strictly through verified `DmaCap` + `Exclusive` `PageCap` ownership
/// (`docs/ARCHITECTURE.md` §6.2 & §6.3).
pub struct DmaPortal<'a, R, L> {
    processes: &'a mut R,
    ledger: &'a mut L,
}

impl<'a, R, L> DmaPortal<'a, R, L> {
    /// Primary code-free constructor binding `processes` and `ledger`.
    #[must_use]
    pub const fn new(processes: &'a mut R, ledger: &'a mut L) -> Self {
        Self { processes, ledger }
    }
}

impl<R: ProcessSpace + ProcessDma, L: DmaMapLedger> DmaPortal<'_, R, L> {
    fn authorize_dma_cap<H: Platform>(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        platform: &mut H,
    ) -> Result<DmaCap, DmaControlFault> {
        match self
            .processes
            .apply_capability(ProcessCapOp::AuthorizeDma { domain, dma_slot }, platform)
        {
            Ok(ProcessCapOutcome::AuthorizedDma(cap)) => Ok(cap),
            Ok(_) => unreachable!("ProcessCapOp::AuthorizeDma always yields AuthorizedDma"),
            Err(err) => Err(DmaControlFault::Process(err)),
        }
    }

    /// Validates `DmaCap` + `Exclusive` `PageCap`, pins the physical frame in `DmaQuarantine`,
    /// and programs a single [`SocDmaTransfer`] into `platform`.
    pub fn submit_soc_dma<H: Platform>(
        &mut self,
        domain: DomainId,
        request: SocDmaRequest,
        platform: &mut H,
    ) -> Result<SocDmaReceipt, DmaControlFault> {
        let dma_cap = self.authorize_dma_cap(domain, request.dma_slot(), platform)?;
        let frame = self
            .processes
            .pin_dma_page(domain, request.dma_slot(), request.page_slot())
            .map_err(DmaControlFault::Process)?;

        let transfer = SocDmaTransfer::new(
            dma_cap.stream(),
            frame,
            request.range(),
            request.direction(),
            request.peripheral_addr(),
        );
        if let Err(plat_err) = platform.apply(KernelIntent::SubmitSocDma(transfer)) {
            let _ = self
                .processes
                .unpin_dma_page(domain, request.dma_slot(), request.page_slot());
            return Err(DmaControlFault::Platform(plat_err));
        }

        Ok(SocDmaReceipt::new(
            dma_cap.stream(),
            frame,
            request.range(),
            request.direction(),
        ))
    }

    /// Transactionally validates and pins all requests in `batch` before programming any hardware
    /// DMA descriptor, amortizing syscall cost while guaranteeing zero partial hardware starts on
    /// capability or quota failures.
    pub fn submit_soc_dma_batch<H: Platform>(
        &mut self,
        domain: DomainId,
        batch: &SocDmaBatch,
        platform: &mut H,
    ) -> Result<SocDmaBatchReceipt, DmaControlFault> {
        if batch.is_empty() {
            return Err(DmaControlFault::EmptyBatch);
        }

        let requests = batch.requests();
        let mut prepared = [SocDmaTransfer::new(
            DmaStreamId::new(0),
            FrameAddress::from_frame_index(0),
            DmaByteRange::whole_page(),
            DmaDirection::ToDevice,
            0,
        ); MAX_SOC_DMA_BATCH];
        let mut pinned_count = 0usize;

        // Phase 1: Validate every DmaCap + Exclusive PageCap and pin all frames transactionally.
        for (idx, req) in requests.iter().enumerate() {
            let dma_cap = match self.authorize_dma_cap(domain, req.dma_slot(), platform) {
                Ok(cap) => cap,
                Err(err) => {
                    self.rollback_pins(domain, &requests[..pinned_count]);
                    return Err(err);
                }
            };
            let frame = match self
                .processes
                .pin_dma_page(domain, req.dma_slot(), req.page_slot())
            {
                Ok(frame) => frame,
                Err(err) => {
                    self.rollback_pins(domain, &requests[..pinned_count]);
                    return Err(DmaControlFault::Process(err));
                }
            };
            prepared[idx] = SocDmaTransfer::new(
                dma_cap.stream(),
                frame,
                req.range(),
                req.direction(),
                req.peripheral_addr(),
            );
            pinned_count += 1;
        }

        // Phase 2: Submit each verified physical transfer to the Platform SoC DMA engine.
        let mut receipts = SocDmaBatchReceipt::new();
        for (idx, transfer) in prepared[..pinned_count].iter().copied().enumerate() {
            if let Err(plat_err) = platform.apply(KernelIntent::SubmitSocDma(transfer)) {
                // Roll back only unsubmitted pins (hardware never saw them). Already-submitted
                // transfers MUST remain pinned until a verified hardware reset or completion;
                // emit deduplicated QuiesceDma intents for every stream already started.
                self.rollback_pins(domain, &requests[idx..pinned_count]);
                let mut quiesced = PurgedIommuStreams::new();
                for prev in &prepared[..idx] {
                    quiesced.insert_unique(prev.stream());
                }
                for &stream in quiesced.streams() {
                    let _ = platform.apply(KernelIntent::QuiesceDma(stream));
                }
                return Err(DmaControlFault::Platform(plat_err));
            }
            receipts.push(SocDmaReceipt::new(
                transfer.stream(),
                transfer.frame(),
                transfer.range(),
                transfer.direction(),
            ));
        }

        Ok(receipts)
    }

    fn rollback_pins(&mut self, domain: DomainId, requests: &[SocDmaRequest]) {
        for req in requests {
            let _ = self
                .processes
                .unpin_dma_page(domain, req.dma_slot(), req.page_slot());
        }
    }

    /// Retires a completed SoC DMA transfer on `platform` and unpins the physical frame.
    pub fn complete_soc_dma<H: Platform>(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
        platform: &mut H,
    ) -> Result<FrameAddress, DmaControlFault> {
        let dma_cap = self.authorize_dma_cap(domain, dma_slot, platform)?;
        let frame = self
            .processes
            .unpin_dma_page(domain, dma_slot, page_slot)
            .map_err(DmaControlFault::Process)?;
        if let Err(plat_err) = platform.apply(KernelIntent::CompleteSocDma {
            stream: dma_cap.stream(),
            frame,
        }) {
            let _ = self.processes.pin_dma_page(domain, dma_slot, page_slot);
            return Err(DmaControlFault::Platform(plat_err));
        }
        Ok(frame)
    }

    /// Maps an owned `Exclusive` `PageCap` into the hardware IOMMU/SMMU table of `dma_slot`'s
    /// stream at `request.iova()`.
    ///
    /// Rejects immediately with [`DmaControlFault::IommuAbsent`] on IOMMU-less boards
    /// (`DriverAdmissionPolicy::RequireVerifiedSafeRust`), preventing silent security downgrade.
    pub fn map_iommu_page<H: Platform>(
        &mut self,
        domain: DomainId,
        request: IommuMapRequest,
        platform: &mut H,
    ) -> Result<IommuMapping, DmaControlFault> {
        if platform.capabilities().bus_master_policy()
            != DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        {
            return Err(DmaControlFault::IommuAbsent);
        }
        if request.iova().is_null() {
            return Err(DmaControlFault::Iommu(IommuFault::NullIovaForbidden));
        }

        let dma_cap = self.authorize_dma_cap(domain, request.dma_slot(), platform)?;
        let frame = self
            .processes
            .pin_dma_page(domain, request.dma_slot(), request.page_slot())
            .map_err(DmaControlFault::Process)?;

        let binding = DomainIommuBinding::new(
            domain,
            dma_cap.stream(),
            request.iova(),
            request.page_slot(),
            frame,
        );
        if let Err(ledger_err) = self.ledger.record(binding) {
            let _ = self
                .processes
                .unpin_dma_page(domain, request.dma_slot(), request.page_slot());
            return Err(ledger_err);
        }

        let mapping = IommuMapping::new(dma_cap.stream(), request.iova(), frame, request.access());
        if let Err(plat_err) = platform.apply(KernelIntent::MapIommu(mapping)) {
            let _ = self.ledger.remove(
                domain,
                dma_cap.stream(),
                request.iova(),
                request.page_slot(),
            );
            let _ = self
                .processes
                .unpin_dma_page(domain, request.dma_slot(), request.page_slot());
            return Err(DmaControlFault::Platform(plat_err));
        }

        Ok(mapping)
    }

    /// Unmaps `iova` from `dma_slot`'s hardware IOMMU/SMMU stream, flushes its IOTLB, and only
    /// then unpins the physical frame from `DmaQuarantine`.
    pub fn unmap_iommu_page<H: Platform>(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
        iova: IoVirtualPage,
        platform: &mut H,
    ) -> Result<FrameAddress, DmaControlFault> {
        if platform.capabilities().bus_master_policy()
            != DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        {
            return Err(DmaControlFault::IommuAbsent);
        }
        if iova.is_null() {
            return Err(DmaControlFault::Iommu(IommuFault::NullIovaForbidden));
        }

        let dma_cap = self.authorize_dma_cap(domain, dma_slot, platform)?;
        let binding = self
            .ledger
            .remove(domain, dma_cap.stream(), iova, page_slot)?;

        if let Err(plat_err) = platform.apply(KernelIntent::UnmapIommu {
            stream: dma_cap.stream(),
            iova,
        }) {
            let _ = self.ledger.record(binding);
            return Err(DmaControlFault::Platform(plat_err));
        }

        if let Err(plat_err) = platform.apply(KernelIntent::FlushIotlb(dma_cap.stream())) {
            // Retain ledger entry so crash/termination teardown still purges this stream's IOTLB.
            let _ = self.ledger.record(binding);
            return Err(DmaControlFault::Platform(plat_err));
        }

        self.processes
            .unpin_dma_page(domain, dma_slot, page_slot)
            .map_err(DmaControlFault::Process)
    }

    /// Purges all IOMMU ledger bindings owned by `domain` and commands `platform` to tear down
    /// each affected stream's device page tables (e.g. on driver crash or termination).
    pub fn purge_domain_iommu<H: Platform>(
        &mut self,
        domain: DomainId,
        platform: &mut H,
    ) -> Result<PurgedIommuStreams, DmaControlFault> {
        let purged = self.ledger.purge_domain(domain);
        if platform.capabilities().bus_master_policy()
            == DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        {
            for &stream in purged.streams() {
                platform
                    .apply(KernelIntent::PurgeIommuStream(stream))
                    .map_err(DmaControlFault::Platform)?;
            }
        }
        Ok(purged)
    }

    fn imbue<H: Platform>(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
        platform: &mut H,
    ) -> Result<(), DmaControlFault> {
        self.processes
            .advance(ProcessStep::ImbueReply { domain, payload }, platform)
            .map(|_| ())
            .map_err(DmaControlFault::Process)
    }

    /// Executes `DmaSubmit`, `DmaComplete`, `IommuMap`, and `IommuUnmap` unified IPC syscalls;
    /// returns `Ok(None)` for all other verbs.
    pub fn execute_dma_syscall<H: Platform>(
        &mut self,
        origin: DomainId,
        request: SyscallPayload,
        platform: &mut H,
    ) -> Result<Option<ScheduleDecision>, DmaControlFault> {
        let control = request.control();
        let words = request.words();
        match control.verb() {
            IpcVerb::DmaSubmit => {
                let Ok(page_idx) = u16::try_from(words[0]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let offset = (words[1] & 0xffff) as u16;
                let len = ((words[1] >> 16) & 0xffff) as u16;
                let Some(range) = DmaByteRange::new(offset, len) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let Some(direction) = DmaDirection::from_abi_byte(((words[1] >> 32) & 0xff) as u8)
                else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let req = SocDmaRequest::new(
                    control.channel(),
                    CapSlot::new(page_idx),
                    range,
                    direction,
                    words[2],
                );
                let reply = match self.submit_soc_dma(origin, req, platform) {
                    Ok(receipt) => SyscallPayload::ipc_delivery(
                        [
                            receipt.frame().raw() + receipt.range().offset() as u64,
                            0,
                            0,
                            0,
                            0,
                            0,
                        ],
                        CapTransfer::None,
                    ),
                    Err(DmaControlFault::Process(ProcessFault::Capability(_))) => {
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability)
                    }
                    Err(_) => SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                };
                self.imbue(origin, reply, platform)?;
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            IpcVerb::DmaComplete => {
                let Ok(page_idx) = u16::try_from(words[0]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let reply = match self.complete_soc_dma(
                    origin,
                    control.channel(),
                    CapSlot::new(page_idx),
                    platform,
                ) {
                    Ok(frame) => SyscallPayload::ipc_delivery(
                        [frame.raw(), 0, 0, 0, 0, 0],
                        CapTransfer::None,
                    ),
                    Err(DmaControlFault::Process(ProcessFault::Capability(_))) => {
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability)
                    }
                    Err(_) => SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                };
                self.imbue(origin, reply, platform)?;
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            IpcVerb::IommuMap => {
                let Ok(page_idx) = u16::try_from(words[0]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let Some(iova) = IoVirtualPage::from_aligned(words[1]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let Some(access) = DmaAccess::from_abi_byte((words[2] & 0xff) as u8) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let req =
                    IommuMapRequest::new(control.channel(), CapSlot::new(page_idx), iova, access);
                let reply = match self.map_iommu_page(origin, req, platform) {
                    Ok(mapping) => SyscallPayload::ipc_delivery(
                        [mapping.iova().raw(), 0, 0, 0, 0, 0],
                        CapTransfer::None,
                    ),
                    Err(DmaControlFault::Process(ProcessFault::Capability(_))) => {
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability)
                    }
                    Err(_) => SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                };
                self.imbue(origin, reply, platform)?;
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            IpcVerb::IommuUnmap => {
                let Ok(page_idx) = u16::try_from(words[0]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let Some(iova) = IoVirtualPage::from_aligned(words[1]) else {
                    self.imbue(
                        origin,
                        SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                        platform,
                    )?;
                    return Ok(Some(ScheduleDecision::Unchanged(origin)));
                };
                let reply = match self.unmap_iommu_page(
                    origin,
                    control.channel(),
                    CapSlot::new(page_idx),
                    iova,
                    platform,
                ) {
                    Ok(frame) => SyscallPayload::ipc_delivery(
                        [frame.raw(), 0, 0, 0, 0, 0],
                        CapTransfer::None,
                    ),
                    Err(DmaControlFault::Process(ProcessFault::Capability(_))) => {
                        SyscallPayload::ipc_error(IpcStatus::InvalidCapability)
                    }
                    Err(_) => SyscallPayload::ipc_error(IpcStatus::TransferRejected),
                };
                self.imbue(origin, reply, platform)?;
                Ok(Some(ScheduleDecision::Unchanged(origin)))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FkConsole;

    #[test]
    fn dma_byte_range_enforces_cache_line_alignment_and_4kib_bounds() {
        assert!(DmaByteRange::new(0, 0).is_none());
        assert!(DmaByteRange::new(1, 64).is_none());
        assert!(DmaByteRange::new(63, 64).is_none());
        assert!(DmaByteRange::new(4032, 65).is_none());
        assert!(DmaByteRange::new(4096, 1).is_none());

        let r = DmaByteRange::new(64, 512).unwrap();
        assert_eq!(r.offset(), 64);
        assert_eq!(r.len(), 512);
        assert!(!r.is_empty());

        let tail = DmaByteRange::new(4032, 64).unwrap();
        assert_eq!(tail.offset(), 4032);
        assert_eq!(tail.len(), 64);

        let whole = DmaByteRange::whole_page();
        assert_eq!(whole.offset(), 0);
        assert_eq!(whole.len(), 4096);
    }

    #[test]
    fn dma_direction_maps_abi_bytes_and_minimum_iommu_access() {
        for dir in [
            DmaDirection::ToDevice,
            DmaDirection::FromDevice,
            DmaDirection::Bidirectional,
        ] {
            assert_eq!(DmaDirection::from_abi_byte(dir.to_abi_byte()), Some(dir));
        }
        assert_eq!(DmaDirection::from_abi_byte(0), None);
        assert_eq!(DmaDirection::from_abi_byte(9), None);
        assert_eq!(
            DmaDirection::ToDevice.required_access(),
            DmaAccess::DeviceReadOnly
        );
        assert_eq!(
            DmaDirection::FromDevice.required_access(),
            DmaAccess::DeviceWriteOnly
        );
        assert_eq!(
            DmaDirection::Bidirectional.required_access(),
            DmaAccess::DeviceReadWrite
        );
    }

    #[test]
    fn safe_sealed_counted_and_traced_soc_dma_engine_decorators_compose() {
        let mut fk = FkSocDmaEngine::<4>::new();
        let mut counts = SocDmaCounts::new();
        let mut log = FkConsole::<1024>::new();

        let s0 = DmaStreamId::new(0);
        let s_bad = DmaStreamId::new(4);
        let f0 = FrameAddress::from_frame_index(0x200);
        let f1 = FrameAddress::from_frame_index(0x201);
        let f2 = FrameAddress::from_frame_index(0x202);
        let range = DmaByteRange::new(64, 256).unwrap();

        {
            let mut engine = TracedSocDmaEngine::new(
                CountedSocDmaEngine::new(&mut counts, SafeSocDmaEngine::new(4, 2, &mut fk)),
                &mut log,
            );

            assert_eq!(
                engine.submit(SocDmaTransfer::new(
                    s_bad,
                    f0,
                    range,
                    DmaDirection::ToDevice,
                    0x3f20_1000
                )),
                Err(DmaEngineFault::StreamOutOfRange)
            );

            engine
                .submit(SocDmaTransfer::new(
                    s0,
                    f0,
                    range,
                    DmaDirection::ToDevice,
                    0x3f20_1000,
                ))
                .unwrap();
            engine
                .submit(SocDmaTransfer::new(
                    s0,
                    f1,
                    range,
                    DmaDirection::FromDevice,
                    0x3f20_1000,
                ))
                .unwrap();
            assert_eq!(
                engine.submit(SocDmaTransfer::new(
                    s0,
                    f2,
                    range,
                    DmaDirection::Bidirectional,
                    0x3f20_1000
                )),
                Err(DmaEngineFault::QuotaExceeded)
            );

            engine.complete(s0, f0).unwrap();
            assert_eq!(engine.quiesce(s0), Ok(1));
        }

        let mut sealed = SealedSocDmaEngine::new(&mut fk);
        assert_eq!(
            sealed.submit(SocDmaTransfer::new(
                s0,
                f2,
                range,
                DmaDirection::ToDevice,
                0x3f20_1000
            )),
            Err(DmaEngineFault::Sealed)
        );
        assert_eq!(sealed.quiesce(s0), Ok(0));

        assert_eq!(fk.in_flight_count(), 0);
        assert_eq!(fk.submitted_total(), 2);
        assert_eq!(counts.submitted(), 2);
        assert_eq!(counts.completed(), 1);
        assert_eq!(counts.quiesced_streams(), 1);
        assert_eq!(counts.aborted_transfers(), 1);
        assert_eq!(counts.faulted(), 2);
        assert!(log.text().unwrap().contains("[SOC-DMA] "));
    }

    #[test]
    fn table_dma_map_ledger_enforces_uniqueness_and_purges_by_domain() {
        let mut ledger = TableDmaMapLedger::<4>::new();
        let d1 = DomainId::new(1);
        let d2 = DomainId::new(2);
        let s0 = DmaStreamId::new(0);
        let s1 = DmaStreamId::new(1);
        let iova0 = IoVirtualPage::from_page_index(1);
        let iova1 = IoVirtualPage::from_page_index(2);
        let f0 = FrameAddress::from_frame_index(0x10);
        let f1 = FrameAddress::from_frame_index(0x11);

        let b0 = DomainIommuBinding::new(d1, s0, iova0, CapSlot::new(1), f0);
        let b1 = DomainIommuBinding::new(d1, s0, iova1, CapSlot::new(2), f1);
        let b2 = DomainIommuBinding::new(d2, s1, iova0, CapSlot::new(1), f0);

        ledger.record(b0).unwrap();
        assert_eq!(ledger.record(b0), Err(DmaControlFault::AlreadyMapped));
        ledger.record(b1).unwrap();
        ledger.record(b2).unwrap();
        assert_eq!(ledger.active_count(), 3);

        let purged = ledger.purge_domain(d1);
        assert_eq!(purged.streams(), &[s0]);
        assert_eq!(ledger.active_count(), 1);
        assert_eq!(ledger.remove(d2, s1, iova0, CapSlot::new(1)), Ok(b2));
        assert_eq!(ledger.active_count(), 0);
    }
}
