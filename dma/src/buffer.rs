#![forbid(unsafe_code)]

use core::fmt;

use badger_abi::{CapSlot, DmaHandle, ExclusivePage};

use crate::channel::DmaChannel;
use crate::storage::DmaStorage;
use crate::types::{
    DeviceResetProof, DmaAddress, DmaDirection, DmaFault, DmaRange, DmaRequest, DmaTicket,
    TransferProgress,
};

/// CPU-owned, linear (non-`Copy`, non-`Clone`) DMA buffer bound to an [`ExclusivePage`] capability.
///
/// While a buffer is in the [`DmaBuf`] typestate, the CPU holds exclusive read/write access to
/// its cache-line/page-aligned backing storage `B`, and no hardware DMA engine is touching it.
/// Calling [`submit`](Self::submit) consumes `self` by value and transitions it into
/// [`InFlightDma`], making CPU/DMA aliasing a compile-time error in `#![forbid(unsafe_code)]` drivers.
pub struct DmaBuf<B> {
    storage: B,
    page: ExclusivePage,
    bus_addr: DmaAddress,
}

impl<B> DmaBuf<B> {
    /// Primary code-free constructor binding aligned `storage`, its [`ExclusivePage`], and `bus_addr`.
    #[must_use]
    pub const fn new(storage: B, page: ExclusivePage, bus_addr: DmaAddress) -> Self {
        Self {
            storage,
            page,
            bus_addr,
        }
    }

    /// Returns the device-visible [`DmaAddress`] of this buffer.
    #[must_use]
    pub const fn bus_addr(&self) -> DmaAddress {
        self.bus_addr
    }

    /// Returns the `CapTable` [`CapSlot`] of the owned [`ExclusivePage`].
    #[must_use]
    pub const fn page_slot(&self) -> CapSlot {
        self.page.slot()
    }

    /// Consumes this CPU-owned buffer and yields `(storage, page, bus_addr)`.
    #[must_use]
    pub fn into_parts(self) -> (B, ExclusivePage, DmaAddress) {
        (self.storage, self.page, self.bus_addr)
    }
}

impl<B: DmaStorage> DmaBuf<B> {
    /// Returns the compile-time capacity in bytes of the backing [`DmaStorage`].
    #[must_use]
    pub const fn capacity(&self) -> usize {
        B::CAPACITY
    }

    /// Borrows the CPU-owned DMA payload bytes immutably.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.storage.as_bytes()
    }

    /// Borrows the CPU-owned DMA payload bytes mutably.
    #[must_use]
    pub fn as_bytes_mut(&mut self) -> &mut [u8] {
        self.storage.as_bytes_mut()
    }

    /// Zeroes all bytes in the backing storage.
    pub fn scrub(&mut self) {
        self.storage.scrub();
    }

    /// Copies `src` into this buffer starting at `offset`, returning the validated [`DmaRange`].
    pub fn write_from(&mut self, offset: usize, src: &[u8]) -> Result<DmaRange, DmaFault> {
        let range = DmaRange::new(offset, src.len()).verify_within(B::CAPACITY)?;
        let dst = &mut self.storage.as_bytes_mut()[range.offset()..range.offset() + range.len()];
        dst.copy_from_slice(src);
        Ok(range)
    }

    /// Returns a bounds-checked immutable byte slice covering `range`.
    pub fn slice(&self, range: DmaRange) -> Result<&[u8], DmaFault> {
        let validated = range.verify_within(B::CAPACITY)?;
        Ok(&self.storage.as_bytes()[validated.offset()..validated.offset() + validated.len()])
    }

    /// Transfers ownership of this buffer from CPU to hardware, returning [`InFlightDma`].
    ///
    /// On validation or channel error, returns [`SubmitFault`] containing both the [`DmaFault`]
    /// and the unconsumed [`DmaBuf`] so linear ownership is never lost.
    pub fn submit<C: DmaChannel>(
        self,
        channel: &mut C,
        dma: DmaHandle,
        range: DmaRange,
        direction: DmaDirection,
    ) -> Result<InFlightDma<B>, SubmitFault<B>> {
        if let Err(fault) = self.bus_addr.verify_cache_line_aligned() {
            return Err(SubmitFault::new(fault, self));
        }
        let validated_range = match range.verify_within(B::CAPACITY) {
            Ok(r) => r,
            Err(fault) => return Err(SubmitFault::new(fault, self)),
        };
        let request = DmaRequest::new(
            dma,
            self.page.slot(),
            self.bus_addr,
            validated_range,
            direction,
        );
        match channel.submit(request) {
            Ok(ticket) => Ok(InFlightDma::new(
                self.storage,
                self.page,
                self.bus_addr,
                dma,
                ticket,
                validated_range,
                direction,
            )),
            Err(fault) => Err(SubmitFault::new(fault, self)),
        }
    }
}

impl<B: DmaStorage> fmt::Debug for DmaBuf<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "DmaBuf(slot={}, addr={}, cap={})",
            self.page.slot().index(),
            self.bus_addr,
            B::CAPACITY
        )
    }
}

/// Cohesive error returned by [`DmaBuf::submit`] carrying both the [`DmaFault`] and the
/// unconsumed [`DmaBuf`] so the linear [`ExclusivePage`] is never leaked.
pub struct SubmitFault<B> {
    fault: DmaFault,
    buf: DmaBuf<B>,
}

impl<B> SubmitFault<B> {
    /// Primary code-free constructor pairing `fault` and the unconsumed `buf`.
    #[must_use]
    pub const fn new(fault: DmaFault, buf: DmaBuf<B>) -> Self {
        Self { fault, buf }
    }

    /// Returns the underlying [`DmaFault`].
    #[must_use]
    pub const fn fault(&self) -> DmaFault {
        self.fault
    }

    /// Reclaims the unconsumed [`DmaBuf`].
    #[must_use]
    pub fn into_buf(self) -> DmaBuf<B> {
        self.buf
    }

    /// Splits this failure into `(DmaFault, DmaBuf<B>)`.
    #[must_use]
    pub fn into_parts(self) -> (DmaFault, DmaBuf<B>) {
        (self.fault, self.buf)
    }
}

impl<B: DmaStorage> fmt::Debug for SubmitFault<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SubmitFault({}, {:?})", self.fault, self.buf)
    }
}

/// Hardware-owned DMA buffer typestate: zero CPU byte access is possible until hardware completion.
///
/// While a buffer is in [`InFlightDma`], neither its backing storage nor its [`ExclusivePage`]
/// can be read, written, or extracted in safe Rust. Ownership returns to [`DmaBuf`] strictly
/// through [`poll`](Self::poll) observing [`TransferProgress::Completed`], or moves into
/// [`QuarantinedDma`] through [`abort`](Self::abort).
pub struct InFlightDma<B> {
    storage: B,
    page: ExclusivePage,
    bus_addr: DmaAddress,
    dma: DmaHandle,
    ticket: DmaTicket,
    range: DmaRange,
    direction: DmaDirection,
}

impl<B> InFlightDma<B> {
    const fn new(
        storage: B,
        page: ExclusivePage,
        bus_addr: DmaAddress,
        dma: DmaHandle,
        ticket: DmaTicket,
        range: DmaRange,
        direction: DmaDirection,
    ) -> Self {
        Self {
            storage,
            page,
            bus_addr,
            dma,
            ticket,
            range,
            direction,
        }
    }

    /// Returns the [`DmaTicket`] tracking this hardware transfer.
    #[must_use]
    pub const fn ticket(&self) -> DmaTicket {
        self.ticket
    }

    /// Returns the [`DmaHandle`] bound to this in-flight transfer.
    #[must_use]
    pub const fn dma_handle(&self) -> DmaHandle {
        self.dma
    }

    /// Returns the base [`DmaAddress`] of this in-flight buffer.
    #[must_use]
    pub const fn bus_addr(&self) -> DmaAddress {
        self.bus_addr
    }

    /// Returns the active [`DmaRange`] being transferred by hardware.
    #[must_use]
    pub const fn range(&self) -> DmaRange {
        self.range
    }

    /// Returns the active [`DmaDirection`].
    #[must_use]
    pub const fn direction(&self) -> DmaDirection {
        self.direction
    }

    /// Polls `channel` for completion, transitioning back to [`DmaBuf`] strictly when finished.
    ///
    /// Rejects hostile or buggy hardware reporting `bytes_transferred > self.range.len()` with
    /// [`DmaFault::OutOfBounds`] while preserving [`InFlightDma`] for quarantine.
    pub fn poll<C: DmaChannel>(self, channel: &mut C) -> PollOutcome<B> {
        match channel.poll(self.ticket) {
            Ok(TransferProgress::Pending) => PollOutcome::Pending(self),
            Ok(TransferProgress::Completed { bytes_transferred }) => {
                if bytes_transferred > self.range.len() {
                    return PollOutcome::Faulted(InFlightFault::new(DmaFault::OutOfBounds, self));
                }
                PollOutcome::Completed(CompletedDma::new(
                    DmaBuf::new(self.storage, self.page, self.bus_addr),
                    self.range,
                    bytes_transferred,
                    self.direction,
                ))
            }
            Err(fault) => PollOutcome::Faulted(InFlightFault::new(fault, self)),
        }
    }

    /// Aborts this in-flight transfer and moves the buffer into [`QuarantinedDma`].
    ///
    /// Prevents CPU reuse of potentially active zombie-DMA memory until a verified
    /// [`DeviceResetProof`] proves the hardware engine has been quiesced.
    pub fn abort<C: DmaChannel>(
        self,
        channel: &mut C,
    ) -> Result<QuarantinedDma<B>, InFlightFault<B>> {
        match channel.abort(self.ticket) {
            Ok(()) => Ok(QuarantinedDma::new(
                self.storage,
                self.page,
                self.bus_addr,
                self.dma,
                self.ticket,
            )),
            Err(fault) => Err(InFlightFault::new(fault, self)),
        }
    }
}

impl<B> fmt::Debug for InFlightDma<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "InFlightDma(ticket={}, dma={}, addr={}, range={}, dir={})",
            self.ticket, self.dma, self.bus_addr, self.range, self.direction
        )
    }
}

/// Successful completion payload returning CPU ownership of a [`DmaBuf`] plus transfer metadata.
pub struct CompletedDma<B> {
    buf: DmaBuf<B>,
    range: DmaRange,
    bytes_transferred: usize,
    direction: DmaDirection,
}

impl<B> CompletedDma<B> {
    /// Primary code-free constructor pairing the reclaimed `buf` with `range`, `bytes_transferred`, and `direction`.
    #[must_use]
    pub const fn new(
        buf: DmaBuf<B>,
        range: DmaRange,
        bytes_transferred: usize,
        direction: DmaDirection,
    ) -> Self {
        Self {
            buf,
            range,
            bytes_transferred,
            direction,
        }
    }

    /// Returns the submitted [`DmaRange`].
    #[must_use]
    pub const fn range(&self) -> DmaRange {
        self.range
    }

    /// Returns the number of bytes reported transferred by hardware (`<= self.range().len()`).
    #[must_use]
    pub const fn bytes_transferred(&self) -> usize {
        self.bytes_transferred
    }

    /// Returns the completed [`DmaDirection`].
    #[must_use]
    pub const fn direction(&self) -> DmaDirection {
        self.direction
    }

    /// Borrows the reclaimed [`DmaBuf`] immutably.
    #[must_use]
    pub const fn buf(&self) -> &DmaBuf<B> {
        &self.buf
    }

    /// Consumes this wrapper and yields the reclaimed [`DmaBuf`].
    #[must_use]
    pub fn into_buf(self) -> DmaBuf<B> {
        self.buf
    }

    /// Splits this completion into `(DmaBuf<B>, bytes_transferred, direction)`.
    #[must_use]
    pub fn into_parts(self) -> (DmaBuf<B>, usize, DmaDirection) {
        (self.buf, self.bytes_transferred, self.direction)
    }
}

impl<B: DmaStorage> CompletedDma<B> {
    /// Borrows the exact byte slice transferred by hardware (`offset .. offset + bytes_transferred`).
    #[must_use]
    pub fn transferred_bytes(&self) -> &[u8] {
        let start = self.range.offset();
        let end = start + self.bytes_transferred;
        &self.buf.as_bytes()[start..end]
    }
}

/// Cohesive error returned when polling or aborting an [`InFlightDma`] fails, preserving the
/// linear [`InFlightDma`] handle so it can be retried or quarantined.
pub struct InFlightFault<B> {
    fault: DmaFault,
    in_flight: InFlightDma<B>,
}

impl<B> InFlightFault<B> {
    /// Primary code-free constructor pairing `fault` with the preserved `in_flight` handle.
    #[must_use]
    pub const fn new(fault: DmaFault, in_flight: InFlightDma<B>) -> Self {
        Self { fault, in_flight }
    }

    /// Returns the underlying [`DmaFault`].
    #[must_use]
    pub const fn fault(&self) -> DmaFault {
        self.fault
    }

    /// Reclaims the preserved [`InFlightDma`] handle.
    #[must_use]
    pub fn into_in_flight(self) -> InFlightDma<B> {
        self.in_flight
    }

    /// Splits this failure into `(DmaFault, InFlightDma<B>)`.
    #[must_use]
    pub fn into_parts(self) -> (DmaFault, InFlightDma<B>) {
        (self.fault, self.in_flight)
    }
}

impl<B> fmt::Debug for InFlightFault<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InFlightFault({}, {:?})", self.fault, self.in_flight)
    }
}

/// Exhaustive outcome of polling an [`InFlightDma`].
pub enum PollOutcome<B> {
    /// Hardware transfer is still running; buffer remains in [`InFlightDma`].
    Pending(InFlightDma<B>),
    /// Hardware transfer finished; CPU ownership is restored via [`CompletedDma`].
    Completed(CompletedDma<B>),
    /// Channel poll failed; buffer remains in [`InFlightDma`] inside [`InFlightFault`].
    Faulted(InFlightFault<B>),
}

/// Quarantined DMA buffer typestate entered after aborting an in-flight transfer.
///
/// Mirrors Badger OS's DMA quarantine invariant: neither the CPU nor new DMA submissions may
/// touch a quarantined buffer until a matching [`DeviceResetProof`] authorizes scrubbing and
/// reclamation back into [`DmaBuf`].
pub struct QuarantinedDma<B> {
    storage: B,
    page: ExclusivePage,
    bus_addr: DmaAddress,
    dma: DmaHandle,
    aborted_ticket: DmaTicket,
}

impl<B> QuarantinedDma<B> {
    const fn new(
        storage: B,
        page: ExclusivePage,
        bus_addr: DmaAddress,
        dma: DmaHandle,
        aborted_ticket: DmaTicket,
    ) -> Self {
        Self {
            storage,
            page,
            bus_addr,
            dma,
            aborted_ticket,
        }
    }

    /// Returns the [`DmaHandle`] of the device whose reset is required to release this buffer.
    #[must_use]
    pub const fn dma_handle(&self) -> DmaHandle {
        self.dma
    }

    /// Returns the [`DmaTicket`] that was aborted.
    #[must_use]
    pub const fn aborted_ticket(&self) -> DmaTicket {
        self.aborted_ticket
    }

    /// Returns the base [`DmaAddress`] of this quarantined buffer.
    #[must_use]
    pub const fn bus_addr(&self) -> DmaAddress {
        self.bus_addr
    }
}

impl<B: DmaStorage> QuarantinedDma<B> {
    /// Scrubs all bytes and restores CPU ownership strictly when `proof` matches this buffer's
    /// [`DmaHandle`]. If `proof` belongs to a different device, returns `Err(self)` unchanged.
    pub fn reclaim_after_reset(
        mut self,
        proof: &DeviceResetProof,
    ) -> Result<DmaBuf<B>, QuarantinedDma<B>> {
        if proof.dma() != self.dma {
            return Err(self);
        }
        self.storage.scrub();
        Ok(DmaBuf::new(self.storage, self.page, self.bus_addr))
    }
}

impl<B> fmt::Debug for QuarantinedDma<B> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "QuarantinedDma(dma={}, aborted={}, addr={})",
            self.dma, self.aborted_ticket, self.bus_addr
        )
    }
}

#[cfg(test)]
mod tests {
    use badger_abi::{CapSlot, DmaHandle, ExclusivePage};

    use super::*;
    use crate::channel::{FakeDma, SafeDma};
    use crate::storage::{CacheLineBuf, DmaPage};

    #[test]
    fn dmabuf_to_in_flight_to_dmabuf_round_trip_preserves_ownership_and_payload() {
        let mut channel = SafeDma::new(FakeDma::<4>::with_latency(1));
        let dma = DmaHandle::new(CapSlot::new(4));
        let mut buf = DmaBuf::new(
            CacheLineBuf::<128>::zeroed(),
            ExclusivePage::from_index(1),
            DmaAddress::new(0x4000_0040),
        );

        let range = buf.write_from(0, b"badger-dma-payload").unwrap();
        assert_eq!(range, DmaRange::new(0, 18));

        let in_flight = buf
            .submit(&mut channel, dma, range, DmaDirection::ToDevice)
            .unwrap();
        let ticket = in_flight.ticket();

        // First poll returns Pending and preserves InFlightDma:
        let in_flight = match in_flight.poll(&mut channel) {
            PollOutcome::Pending(still) => still,
            _ => panic!("expected Pending on first poll"),
        };
        assert_eq!(in_flight.ticket(), ticket);

        // Second poll completes and restores CPU-owned DmaBuf:
        let completed = match in_flight.poll(&mut channel) {
            PollOutcome::Completed(done) => done,
            _ => panic!("expected Completed on second poll"),
        };
        assert_eq!(completed.bytes_transferred(), 18);
        assert_eq!(completed.direction(), DmaDirection::ToDevice);
        assert_eq!(completed.transferred_bytes(), b"badger-dma-payload");
        let recovered = completed.into_buf();
        assert_eq!(recovered.slice(range).unwrap(), b"badger-dma-payload");
        assert_eq!(recovered.page_slot(), CapSlot::new(1));
    }

    #[test]
    fn in_flight_poll_rejects_oversized_hardware_completion_length() {
        struct OversizedDma;
        impl DmaChannel for OversizedDma {
            fn submit(&mut self, _request: DmaRequest) -> Result<DmaTicket, DmaFault> {
                Ok(DmaTicket::new(77))
            }
            fn poll(&mut self, _ticket: DmaTicket) -> Result<TransferProgress, DmaFault> {
                Ok(TransferProgress::Completed {
                    bytes_transferred: 9999,
                })
            }
            fn abort(&mut self, _ticket: DmaTicket) -> Result<(), DmaFault> {
                Ok(())
            }
        }

        let mut channel = OversizedDma;
        let dma = DmaHandle::new(CapSlot::new(4));
        let buf = DmaBuf::new(
            CacheLineBuf::<64>::zeroed(),
            ExclusivePage::from_index(3),
            DmaAddress::new(0x4000_0000),
        );
        let in_flight = buf
            .submit(
                &mut channel,
                dma,
                DmaRange::full(32),
                DmaDirection::FromDevice,
            )
            .unwrap();
        match in_flight.poll(&mut channel) {
            PollOutcome::Faulted(err) => {
                assert_eq!(err.fault(), DmaFault::OutOfBounds);
                assert_eq!(err.into_in_flight().ticket(), DmaTicket::new(77));
            }
            _ => panic!("expected Faulted(OutOfBounds) for oversized hardware completion"),
        }
    }

    #[test]
    fn failed_submit_reclaims_linear_dmabuf_without_leaking_page() {
        let mut channel = SafeDma::new(FakeDma::<2>::new());
        let dma = DmaHandle::new(CapSlot::new(4));
        let buf = DmaBuf::new(
            DmaPage::zeroed(),
            ExclusivePage::from_index(7),
            DmaAddress::new(0x4000_0010), // misaligned!
        );

        let err = buf
            .submit(
                &mut channel,
                dma,
                DmaRange::full(64),
                DmaDirection::FromDevice,
            )
            .unwrap_err();
        assert_eq!(err.fault(), DmaFault::MisalignedAddress);
        let recovered = err.into_buf();
        assert_eq!(recovered.page_slot(), CapSlot::new(7));
    }

    #[test]
    fn aborted_in_flight_enters_quarantine_and_scrubs_only_after_matching_device_reset() {
        let mut channel = SafeDma::new(FakeDma::<2>::with_latency(5));
        let dma_a = DmaHandle::new(CapSlot::new(4));
        let dma_b = DmaHandle::new(CapSlot::new(5));

        let mut buf = DmaBuf::new(
            CacheLineBuf::<64>::zeroed(),
            ExclusivePage::from_index(9),
            DmaAddress::new(0x4000_1000),
        );
        let range = buf.write_from(0, b"sensitive-dma-bytes").unwrap();
        let in_flight = buf
            .submit(&mut channel, dma_a, range, DmaDirection::Bidirectional)
            .unwrap();

        let quarantined = in_flight.abort(&mut channel).unwrap();
        assert_eq!(quarantined.dma_handle(), dma_a);

        // Wrong device reset proof MUST NOT release quarantine:
        let wrong_proof = DeviceResetProof::new(dma_b, 1);
        let quarantined = quarantined.reclaim_after_reset(&wrong_proof).unwrap_err();

        // Matching device reset proof scrubs buffer and restores DmaBuf:
        let right_proof = DeviceResetProof::new(dma_a, 1);
        let reclaimed = quarantined.reclaim_after_reset(&right_proof).unwrap();
        assert!(reclaimed.as_bytes().iter().all(|&b| b == 0));
        assert_eq!(reclaimed.page_slot(), CapSlot::new(9));
    }
}
