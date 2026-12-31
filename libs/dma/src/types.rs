#![forbid(unsafe_code)]

use core::fmt;

use badger_abi::{CapSlot, DmaHandle, PAGE_SIZE as ABI_PAGE_SIZE};

/// Hardware cache-line alignment granule (`64` bytes) enforced across Badger OS DMA buffers.
///
/// Matches ARMv8-A (`Cortex-A53` / `Cortex-A72`) and `x86_64` data cache line widths so
/// non-coherent cache maintenance never corrupts adjacent Rust variables via false sharing.
pub const CACHE_LINE_SIZE: usize = 64;

/// Architectural 4 KiB page size (`4096` bytes) re-exported from `badger-abi`.
pub const PAGE_SIZE: usize = ABI_PAGE_SIZE;

/// Failure returned by DMA buffer validation, channel submission, polling, or ring operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaFault {
    /// Device/bus address was zero.
    NullAddress,
    /// Device/bus address was not aligned to [`CACHE_LINE_SIZE`] (`64` bytes).
    MisalignedAddress,
    /// Computing `bus_addr + offset` or `offset + len` overflowed integer bounds.
    AddressOverflow,
    /// Transfer length was zero bytes.
    ZeroLength,
    /// Requested transfer range exceeded backing buffer capacity.
    OutOfBounds,
    /// Channel has been sealed (e.g. driver shutdown or quarantine) and rejects new submissions.
    ChannelSealed,
    /// Concurrent in-flight transfer ceiling was reached.
    InFlightLimitReached,
    /// Lifetime submission budget on this channel was exhausted.
    SubmissionBudgetExhausted,
    /// Ticket does not refer to an active in-flight transfer on this channel.
    UnknownTicket,
    /// Underlying DMA controller reported a hardware error code.
    HardwareError(u32),
    /// Cache maintenance (clean or invalidate) failed.
    CacheMaintenanceFailed,
    /// DMA descriptor ring had no empty slot available.
    RingFull,
    /// Target ring slot was not in the `Ready` state.
    SlotNotReady,
    /// Target ring slot was not in the `InFlight` state.
    SlotNotInFlight,
    /// Target ring slot index was out of range for the ring capacity.
    InvalidSlotIndex,
}

impl fmt::Display for DmaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NullAddress => f.write_str("null DMA bus address"),
            Self::MisalignedAddress => {
                f.write_str("DMA bus address is not 64-byte cache-line aligned")
            }
            Self::AddressOverflow => f.write_str("DMA address arithmetic overflow"),
            Self::ZeroLength => f.write_str("zero-length DMA transfer"),
            Self::OutOfBounds => f.write_str("DMA transfer range exceeds buffer capacity"),
            Self::ChannelSealed => f.write_str("DMA channel is sealed against new submissions"),
            Self::InFlightLimitReached => f.write_str("DMA concurrent in-flight limit reached"),
            Self::SubmissionBudgetExhausted => f.write_str("DMA submission budget exhausted"),
            Self::UnknownTicket => f.write_str("unknown or already completed DMA ticket"),
            Self::HardwareError(code) => write!(f, "DMA hardware error (code {code:#x})"),
            Self::CacheMaintenanceFailed => f.write_str("DMA cache maintenance failed"),
            Self::RingFull => f.write_str("DMA descriptor ring is full"),
            Self::SlotNotReady => f.write_str("DMA ring slot is not in Ready state"),
            Self::SlotNotInFlight => f.write_str("DMA ring slot is not in InFlight state"),
            Self::InvalidSlotIndex => f.write_str("DMA ring slot index out of bounds"),
        }
    }
}

/// Direction of data movement for a DMA transfer, governing required cache maintenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DmaDirection {
    /// CPU wrote payload into RAM; device reads from RAM (requires cache clean before submit).
    ToDevice,
    /// Device writes payload into RAM; CPU reads from RAM (requires cache invalidate after complete).
    FromDevice,
    /// Both CPU and device read and write the buffer (requires clean before submit and invalidate after).
    Bidirectional,
}

impl DmaDirection {
    /// Returns `true` when dirty CPU cache lines must be cleaned to RAM before starting DMA.
    #[must_use]
    pub const fn needs_clean(self) -> bool {
        matches!(self, Self::ToDevice | Self::Bidirectional)
    }

    /// Returns `true` when CPU cache lines must be invalidated after DMA completes.
    #[must_use]
    pub const fn needs_invalidate(self) -> bool {
        matches!(self, Self::FromDevice | Self::Bidirectional)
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

/// Device-visible DMA bus/IOVA address bound to a DMA buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaAddress {
    raw: u64,
}

impl DmaAddress {
    /// Primary code-free constructor wrapping a raw device/bus address.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self { raw }
    }

    /// Returns the underlying `u64` bus address.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.raw
    }

    /// Returns `true` when this address is non-null and aligned to [`CACHE_LINE_SIZE`].
    #[must_use]
    pub const fn is_cache_line_aligned(self) -> bool {
        self.raw != 0 && (self.raw & (CACHE_LINE_SIZE as u64 - 1)) == 0
    }

    /// Returns `true` when this address is non-null and aligned to [`PAGE_SIZE`] (`4096` bytes).
    #[must_use]
    pub const fn is_page_aligned(self) -> bool {
        self.raw != 0 && (self.raw & (PAGE_SIZE as u64 - 1)) == 0
    }

    /// Verifies that this address is non-null and strictly [`CACHE_LINE_SIZE`]-aligned.
    pub const fn verify_cache_line_aligned(self) -> Result<Self, DmaFault> {
        if self.raw == 0 {
            Err(DmaFault::NullAddress)
        } else if (self.raw & (CACHE_LINE_SIZE as u64 - 1)) != 0 {
            Err(DmaFault::MisalignedAddress)
        } else {
            Ok(self)
        }
    }

    /// Computes `self + offset` without wrapping overflow.
    pub const fn checked_add(self, offset: usize) -> Result<Self, DmaFault> {
        match self.raw.checked_add(offset as u64) {
            Some(sum) => Ok(Self::new(sum)),
            None => Err(DmaFault::AddressOverflow),
        }
    }
}

impl fmt::Display for DmaAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "dma_addr({:#016x})", self.raw)
    }
}

/// Byte sub-range (`[offset .. offset + len)`) within a DMA buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaRange {
    offset: usize,
    len: usize,
}

impl DmaRange {
    /// Primary code-free constructor binding byte `offset` and `len`.
    #[must_use]
    pub const fn new(offset: usize, len: usize) -> Self {
        Self { offset, len }
    }

    /// Secondary constructor covering `[0..len)`.
    #[must_use]
    pub const fn full(len: usize) -> Self {
        Self::new(0, len)
    }

    /// Returns the starting byte offset inside the buffer.
    #[must_use]
    pub const fn offset(self) -> usize {
        self.offset
    }

    /// Returns the transfer length in bytes.
    #[must_use]
    pub const fn len(self) -> usize {
        self.len
    }

    /// Returns `true` when `len == 0`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Verifies that this range is non-empty and fits completely within `capacity` bytes.
    pub const fn verify_within(self, capacity: usize) -> Result<Self, DmaFault> {
        if self.len == 0 {
            return Err(DmaFault::ZeroLength);
        }
        match self.offset.checked_add(self.len) {
            Some(end) if end <= capacity => Ok(self),
            Some(_) => Err(DmaFault::OutOfBounds),
            None => Err(DmaFault::AddressOverflow),
        }
    }
}

impl fmt::Display for DmaRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}..+{}", self.offset, self.len)
    }
}

/// Opaque hardware submission token associating an in-flight buffer with a DMA channel operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DmaTicket {
    id: u64,
}

impl DmaTicket {
    /// Primary code-free constructor wrapping a channel-assigned submission identifier.
    #[must_use]
    pub const fn new(id: u64) -> Self {
        Self { id }
    }

    /// Returns the underlying submission identifier.
    #[must_use]
    pub const fn id(self) -> u64 {
        self.id
    }
}

impl fmt::Display for DmaTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ticket({})", self.id)
    }
}

/// Immutable descriptor submitted to a [`crate::DmaChannel`] when transitioning
/// a [`crate::DmaBuf`] into [`crate::InFlightDma`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaRequest {
    dma: DmaHandle,
    page_slot: CapSlot,
    bus_addr: DmaAddress,
    range: DmaRange,
    direction: DmaDirection,
}

impl DmaRequest {
    /// Primary code-free constructor binding all fields of a DMA submission descriptor.
    #[must_use]
    pub const fn new(
        dma: DmaHandle,
        page_slot: CapSlot,
        bus_addr: DmaAddress,
        range: DmaRange,
        direction: DmaDirection,
    ) -> Self {
        Self {
            dma,
            page_slot,
            bus_addr,
            range,
            direction,
        }
    }

    /// Returns the `DmaCap` handle authorizing this stream.
    #[must_use]
    pub const fn dma(self) -> DmaHandle {
        self.dma
    }

    /// Returns the `CapTable` slot of the owned `ExclusivePage` backing this transfer.
    #[must_use]
    pub const fn page_slot(self) -> CapSlot {
        self.page_slot
    }

    /// Returns the cache-line-aligned base [`DmaAddress`] of the backing buffer.
    #[must_use]
    pub const fn bus_addr(self) -> DmaAddress {
        self.bus_addr
    }

    /// Returns the requested [`DmaRange`] within the backing buffer.
    #[must_use]
    pub const fn range(self) -> DmaRange {
        self.range
    }

    /// Returns the [`DmaDirection`] of data movement.
    #[must_use]
    pub const fn direction(self) -> DmaDirection {
        self.direction
    }

    /// Computes the starting bus address (`bus_addr + range.offset()`) with overflow checking.
    pub const fn transfer_address(self) -> Result<DmaAddress, DmaFault> {
        self.bus_addr.checked_add(self.range.offset())
    }
}

/// Completion state returned by [`crate::DmaChannel::poll`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferProgress {
    /// Hardware has not yet signaled completion; the buffer remains device-owned.
    Pending,
    /// Hardware completed the transfer of `bytes_transferred` bytes; CPU ownership may resume.
    Completed { bytes_transferred: usize },
}

/// Witness proving that the hardware DMA engine bound to `dma` has been quiesced and reset,
/// authorizing safe reclamation and scrubbing of [`crate::QuarantinedDma`] buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceResetProof {
    dma: DmaHandle,
    epoch: u64,
}

impl DeviceResetProof {
    /// Primary code-free constructor recording the reset `dma` handle and monotonic `epoch`.
    #[must_use]
    pub const fn new(dma: DmaHandle, epoch: u64) -> Self {
        Self { dma, epoch }
    }

    /// Returns the [`DmaHandle`] of the device that was reset.
    #[must_use]
    pub const fn dma(self) -> DmaHandle {
        self.dma
    }

    /// Returns the monotonic reset epoch number.
    #[must_use]
    pub const fn epoch(self) -> u64 {
        self.epoch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dma_address_enforces_non_null_cache_line_and_page_alignment() {
        assert_eq!(
            DmaAddress::new(0).verify_cache_line_aligned(),
            Err(DmaFault::NullAddress)
        );
        assert_eq!(
            DmaAddress::new(0x1020).verify_cache_line_aligned(),
            Err(DmaFault::MisalignedAddress)
        );
        let line_addr = DmaAddress::new(0x1040);
        assert!(line_addr.is_cache_line_aligned());
        assert!(!line_addr.is_page_aligned());
        assert_eq!(line_addr.verify_cache_line_aligned(), Ok(line_addr));

        let page_addr = DmaAddress::new(0x4000_0000);
        assert!(page_addr.is_cache_line_aligned());
        assert!(page_addr.is_page_aligned());
        assert_eq!(
            DmaAddress::new(u64::MAX).checked_add(1),
            Err(DmaFault::AddressOverflow)
        );
    }

    #[test]
    fn dma_range_and_direction_validate_bounds_and_cache_rules() {
        assert_eq!(
            DmaRange::new(0, 0).verify_within(64),
            Err(DmaFault::ZeroLength)
        );
        assert_eq!(
            DmaRange::new(32, 33).verify_within(64),
            Err(DmaFault::OutOfBounds)
        );
        assert_eq!(
            DmaRange::new(usize::MAX, 1).verify_within(64),
            Err(DmaFault::AddressOverflow)
        );
        assert_eq!(
            DmaRange::new(16, 48).verify_within(64),
            Ok(DmaRange::new(16, 48))
        );

        assert!(DmaDirection::ToDevice.needs_clean());
        assert!(!DmaDirection::ToDevice.needs_invalidate());
        assert!(!DmaDirection::FromDevice.needs_clean());
        assert!(DmaDirection::FromDevice.needs_invalidate());
        assert!(DmaDirection::Bidirectional.needs_clean());
        assert!(DmaDirection::Bidirectional.needs_invalidate());
    }
}
