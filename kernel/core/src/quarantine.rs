use core::fmt;
use core::num::{NonZeroU16, NonZeroU64};

use crate::captable::DmaStreamId;
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{DomainId, FrameAddress, PageAccess};
use crate::ownership::{
    FrameDisposition, MemoryFault, OwnershipFault, OwnershipTransition, PageSpace,
};

/// Maximum quarantined frames drained or rebound in a single stream batch.
pub const MAX_QUARANTINED_BATCH: usize = 32;

/// Immutable binding associating a DMA-active physical [`FrameAddress`] with its
/// owning [`DomainId`] and hardware [`DmaStreamId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaPin {
    owner: DomainId,
    stream: DmaStreamId,
    frame: FrameAddress,
}

impl DmaPin {
    /// Primary code-free constructor binding `owner`, `stream`, and `frame`.
    #[must_use]
    pub const fn new(owner: DomainId, stream: DmaStreamId, frame: FrameAddress) -> Self {
        Self {
            owner,
            stream,
            frame,
        }
    }

    /// Returns the user [`DomainId`] that pinned this frame for DMA.
    #[must_use]
    pub const fn owner(self) -> DomainId {
        self.owner
    }

    /// Returns the hardware [`DmaStreamId`] actively targeting this frame.
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the pinned 4 KiB physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }
}

impl fmt::Display for DmaPin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pin(dom={}, stream={}, frame={:#x})",
            self.owner.raw(),
            self.stream.raw(),
            self.frame.raw()
        )
    }
}

/// Monotonic hardware reset attestation proving that the Platform/Adapter has halted and
/// reset `stream` at `epoch`, making its quarantined physical frames safe to recycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamResetProof {
    stream: DmaStreamId,
    epoch: NonZeroU64,
}

impl StreamResetProof {
    /// Primary code-free constructor binding `stream` and monotonic reset `epoch`.
    #[must_use]
    pub const fn new(stream: DmaStreamId, epoch: NonZeroU64) -> Self {
        Self { stream, epoch }
    }

    /// Returns the hardware [`DmaStreamId`] that was reset.
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the strictly monotonic hardware reset epoch.
    #[must_use]
    pub const fn epoch(self) -> NonZeroU64 {
        self.epoch
    }
}

impl fmt::Display for StreamResetProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "reset_proof(stream={}, epoch={})",
            self.stream.raw(),
            self.epoch.get()
        )
    }
}

/// Fixed-capacity `no_std` value object listing physical [`FrameAddress`]es drained from
/// quarantine upon stream reset or rebound to a restarted driver instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuarantinedFrames {
    frames: [FrameAddress; MAX_QUARANTINED_BATCH],
    len: usize,
}

impl QuarantinedFrames {
    const fn from_parts(frames: [FrameAddress; MAX_QUARANTINED_BATCH], len: usize) -> Self {
        Self { frames, len }
    }

    /// Secondary code-free constructor creating an empty frame batch.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts(
            [FrameAddress::from_frame_index(0); MAX_QUARANTINED_BATCH],
            0,
        )
    }

    fn push(&mut self, frame: FrameAddress) -> Result<(), QuarantineFault> {
        if self.len >= MAX_QUARANTINED_BATCH {
            return Err(QuarantineFault::QuarantineTableFull);
        }
        self.frames[self.len] = frame;
        self.len += 1;
        Ok(())
    }

    /// Returns the slice of affected physical [`FrameAddress`]es.
    #[must_use]
    pub fn frames(&self) -> &[FrameAddress] {
        &self.frames[..self.len]
    }

    /// Returns the number of frames in this batch.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` when no frames were affected.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for QuarantinedFrames {
    fn default() -> Self {
        Self::new()
    }
}

/// Current DMA quarantine status of a physical [`FrameAddress`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaFrameStatus {
    /// Frame is not pinned for DMA and not held in quarantine.
    Unpinned,
    /// Frame is actively pinned for DMA by `owner` on `stream`.
    Pinned {
        owner: DomainId,
        stream: DmaStreamId,
    },
    /// Frame was held by a crashed/terminated driver and is quarantined awaiting `stream` reset.
    Quarantined { stream: DmaStreamId },
}

impl DmaFrameStatus {
    /// Returns `true` when the frame is either actively pinned or quarantined for DMA.
    #[must_use]
    pub const fn is_dma_active(self) -> bool {
        !matches!(self, Self::Unpinned)
    }

    /// Returns `true` strictly when the frame is held in kernel quarantine awaiting reset.
    #[must_use]
    pub const fn is_quarantined(self) -> bool {
        matches!(self, Self::Quarantined { .. })
    }
}

/// Cohesive command submitted to [`DmaQuarantine::apply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineCommand {
    /// Marks `pin.frame()` as DMA-active under `(pin.owner(), pin.stream())` within `ceiling_pages`.
    Pin {
        pin: DmaPin,
        ceiling_pages: NonZeroU16,
    },
    /// Clears DMA-active status after a clean hardware transfer completion.
    Unpin(DmaPin),
    /// Atomically transitions `(owner, frame)` from `Pinned` to `Quarantined` on driver crash/exit,
    /// or reports [`QuarantineDisposition::NotDmaActive`] for ordinary non-DMA pages.
    QuarantineIfPinned {
        owner: DomainId,
        frame: FrameAddress,
    },
}

impl fmt::Display for QuarantineCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pin { pin, ceiling_pages } => {
                write!(f, "pin({pin}, ceil={})", ceiling_pages.get())
            }
            Self::Unpin(pin) => write!(f, "unpin({pin})"),
            Self::QuarantineIfPinned { owner, frame } => {
                write!(
                    f,
                    "quarantine_if_pinned(dom={}, frame={:#x})",
                    owner.raw(),
                    frame.raw()
                )
            }
        }
    }
}

/// Outcome returned by [`DmaQuarantine::apply`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineDisposition {
    /// Frame was marked DMA-active.
    Pinned,
    /// Frame was cleanly unpinned after DMA completion.
    Unpinned,
    /// DMA-active frame was isolated into kernel quarantine for `DmaStreamId`.
    Quarantined(DmaStreamId),
    /// Frame was not DMA-active and may be released normally to the [`crate::FramePool`].
    NotDmaActive,
}

/// Failure returned by [`DmaQuarantine`] or [`DmaFrameGuard`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuarantineFault {
    /// [`DomainId::KERNEL`] cannot own user-space DMA pins or rebinds.
    KernelDomainForbidden,
    /// Target [`DmaStreamId`] exceeds [`BoundedDmaQuarantine`]'s configured ceiling.
    StreamOutOfRange,
    /// Target frame is already pinned as DMA-active.
    AlreadyPinned,
    /// Target frame is already isolated in kernel quarantine awaiting reset.
    AlreadyQuarantined,
    /// Target frame is not currently pinned as DMA-active.
    NotPinned,
    /// Acting [`DomainId`] or [`DmaStreamId`] does not match the frame's active DMA pin.
    WrongOwner,
    /// Fixed-capacity active DMA pin table has no free slots remaining.
    PinTableFull,
    /// Fixed-capacity quarantine hold or reset-epoch table has no free slots remaining.
    QuarantineTableFull,
    /// Active DMA pages on this stream or global cap reached its configured ceiling.
    StreamCeilingExceeded,
    /// [`SealedDmaQuarantine`] has been locked against new DMA pins or rebinds.
    QuarantineSealed,
    /// [`StreamResetProof`] epoch is not strictly greater than the last accepted reset epoch.
    StaleResetProof,
    /// Underlying [`PageSpace`] rejected ownership authorization or transition.
    Memory(MemoryFault),
}

impl fmt::Display for QuarantineFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KernelDomainForbidden => f.write_str("kernel domain cannot hold user DMA pins"),
            Self::StreamOutOfRange => f.write_str("DMA stream identifier out of configured bounds"),
            Self::AlreadyPinned => f.write_str("physical frame is already pinned for DMA"),
            Self::AlreadyQuarantined => f.write_str("physical frame is already in DMA quarantine"),
            Self::NotPinned => f.write_str("physical frame is not pinned for DMA"),
            Self::WrongOwner => f.write_str("domain or stream does not own this DMA pin"),
            Self::PinTableFull => f.write_str("kernel DMA pin table is full"),
            Self::QuarantineTableFull => f.write_str("kernel DMA quarantine table is full"),
            Self::StreamCeilingExceeded => f.write_str("DMA stream page ceiling exceeded"),
            Self::QuarantineSealed => f.write_str("DMA quarantine is sealed against new pins"),
            Self::StaleResetProof => f.write_str("stale or replayed DMA stream reset proof"),
            Self::Memory(fault) => write!(f, "underlying page-space fault: {fault:?}"),
        }
    }
}

/// Hardware-blind kernel DMA quarantine contract (`docs/ARCHITECTURE.md` §6).
///
/// Tracks DMA-active physical frames per `(DomainId, DmaStreamId)`, quarantines them
/// automatically when a driver crashes (`panic = "abort"`) or terminates, and releases
/// them strictly after a verified [`StreamResetProof`] or rebind to a restarted driver.
///
/// Contains strictly 4 methods (`< 5` per *Elegant Objects* §3.1) and composes cleanly
/// with [`BoundedDmaQuarantine`], [`CappedDmaQuarantine`], [`SealedDmaQuarantine`],
/// [`CountedDmaQuarantine`], [`TracedDmaQuarantine`], and [`SafeDmaQuarantine`].
pub trait DmaQuarantine {
    /// Applies a [`QuarantineCommand`] (`Pin`, `Unpin`, or `QuarantineIfPinned`).
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault>;

    /// Drains all quarantined frames for `proof.stream()` after verifying monotonic reset `proof`.
    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault>;

    /// Rebinds all quarantined frames of `stream` to restarted driver `new_owner` within `ceiling_pages`.
    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault>;

    /// Reports the current [`DmaFrameStatus`] (`Unpinned`, `Pinned`, or `Quarantined`) of `frame`.
    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus;
}

impl<Q: DmaQuarantine + ?Sized> DmaQuarantine for &mut Q {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        (**self).apply(command)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        (**self).release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        (**self).rebind_stream(stream, new_owner, ceiling_pages)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        (**self).status_of(frame)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuarantinedEntry {
    stream: DmaStreamId,
    frame: FrameAddress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StreamEpoch {
    stream: DmaStreamId,
    last_epoch: NonZeroU64,
}

/// Concrete fixed-capacity `no_std` [`DmaQuarantine`] enforcing per-stream ceilings,
/// atomic crash-time quarantine transitions, and monotonic [`StreamResetProof`] replay defense.
pub struct TableDmaQuarantine<
    const MAX_PINNED: usize,
    const MAX_QUARANTINED: usize,
    const MAX_STREAMS: usize = 16,
> {
    pinned: [Option<DmaPin>; MAX_PINNED],
    quarantined: [Option<QuarantinedEntry>; MAX_QUARANTINED],
    reset_epochs: [Option<StreamEpoch>; MAX_STREAMS],
}

impl<const MAX_PINNED: usize, const MAX_QUARANTINED: usize, const MAX_STREAMS: usize>
    TableDmaQuarantine<MAX_PINNED, MAX_QUARANTINED, MAX_STREAMS>
{
    /// Primary code-free constructor creating an empty DMA quarantine table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pinned: [None; MAX_PINNED],
            quarantined: [None; MAX_QUARANTINED],
            reset_epochs: [None; MAX_STREAMS],
        }
    }

    fn pinned_slot_of(&self, frame: FrameAddress) -> Option<usize> {
        self.pinned
            .iter()
            .position(|slot| matches!(slot, Some(pin) if pin.frame == frame))
    }

    fn quarantined_slot_of(&self, frame: FrameAddress) -> Option<usize> {
        self.quarantined
            .iter()
            .position(|slot| matches!(slot, Some(entry) if entry.frame == frame))
    }

    fn pinned_count_for_stream(&self, stream: DmaStreamId) -> usize {
        self.pinned
            .iter()
            .filter(|slot| matches!(slot, Some(pin) if pin.stream == stream))
            .count()
    }

    fn quarantined_count_for_stream(&self, stream: DmaStreamId) -> usize {
        self.quarantined
            .iter()
            .filter(|slot| matches!(slot, Some(entry) if entry.stream == stream))
            .count()
    }

    fn free_pinned_slots(&self) -> usize {
        self.pinned.iter().filter(|slot| slot.is_none()).count()
    }

    fn verify_and_record_reset_epoch(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<(), QuarantineFault> {
        if let Some(slot) = self
            .reset_epochs
            .iter_mut()
            .find(|slot| matches!(slot, Some(rec) if rec.stream == proof.stream))
        {
            let rec = slot.as_mut().expect("verified stream epoch slot");
            if proof.epoch.get() <= rec.last_epoch.get() {
                return Err(QuarantineFault::StaleResetProof);
            }
            rec.last_epoch = proof.epoch;
            return Ok(());
        }
        let free = self
            .reset_epochs
            .iter()
            .position(Option::is_none)
            .ok_or(QuarantineFault::QuarantineTableFull)?;
        self.reset_epochs[free] = Some(StreamEpoch {
            stream: proof.stream,
            last_epoch: proof.epoch,
        });
        Ok(())
    }
}

impl<const MAX_PINNED: usize, const MAX_QUARANTINED: usize, const MAX_STREAMS: usize> Default
    for TableDmaQuarantine<MAX_PINNED, MAX_QUARANTINED, MAX_STREAMS>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_PINNED: usize, const MAX_QUARANTINED: usize, const MAX_STREAMS: usize> DmaQuarantine
    for TableDmaQuarantine<MAX_PINNED, MAX_QUARANTINED, MAX_STREAMS>
{
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        match command {
            QuarantineCommand::Pin { pin, ceiling_pages } => {
                if pin.owner == DomainId::KERNEL {
                    return Err(QuarantineFault::KernelDomainForbidden);
                }
                if self.pinned_slot_of(pin.frame).is_some() {
                    return Err(QuarantineFault::AlreadyPinned);
                }
                if self.quarantined_slot_of(pin.frame).is_some() {
                    return Err(QuarantineFault::AlreadyQuarantined);
                }
                let stream_in_use = self
                    .pinned_count_for_stream(pin.stream)
                    .saturating_add(self.quarantined_count_for_stream(pin.stream));
                if stream_in_use >= usize::from(ceiling_pages.get()) {
                    return Err(QuarantineFault::StreamCeilingExceeded);
                }
                let free = self
                    .pinned
                    .iter()
                    .position(Option::is_none)
                    .ok_or(QuarantineFault::PinTableFull)?;
                self.pinned[free] = Some(pin);
                Ok(QuarantineDisposition::Pinned)
            }
            QuarantineCommand::Unpin(pin) => {
                if self.quarantined_slot_of(pin.frame).is_some() {
                    return Err(QuarantineFault::AlreadyQuarantined);
                }
                let idx = self
                    .pinned_slot_of(pin.frame)
                    .ok_or(QuarantineFault::NotPinned)?;
                let existing = self.pinned[idx].expect("verified pinned slot");
                if existing.owner != pin.owner || existing.stream != pin.stream {
                    return Err(QuarantineFault::WrongOwner);
                }
                self.pinned[idx] = None;
                Ok(QuarantineDisposition::Unpinned)
            }
            QuarantineCommand::QuarantineIfPinned { owner, frame } => {
                if self.quarantined_slot_of(frame).is_some() {
                    return Err(QuarantineFault::AlreadyQuarantined);
                }
                let Some(pin_idx) = self.pinned_slot_of(frame) else {
                    return Ok(QuarantineDisposition::NotDmaActive);
                };
                let existing = self.pinned[pin_idx].expect("verified pinned slot");
                if existing.owner != owner {
                    return Err(QuarantineFault::WrongOwner);
                }
                let free_q = self
                    .quarantined
                    .iter()
                    .position(Option::is_none)
                    .ok_or(QuarantineFault::QuarantineTableFull)?;
                self.pinned[pin_idx] = None;
                self.quarantined[free_q] = Some(QuarantinedEntry {
                    stream: existing.stream,
                    frame,
                });
                Ok(QuarantineDisposition::Quarantined(existing.stream))
            }
        }
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let count = self.quarantined_count_for_stream(proof.stream);
        if count > MAX_QUARANTINED_BATCH {
            return Err(QuarantineFault::QuarantineTableFull);
        }
        self.verify_and_record_reset_epoch(proof)?;
        let mut drained = QuarantinedFrames::new();
        for slot in &mut self.quarantined {
            if let Some(entry) = *slot {
                if entry.stream == proof.stream {
                    drained.push(entry.frame)?;
                    *slot = None;
                }
            }
        }
        Ok(drained)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        if new_owner == DomainId::KERNEL {
            return Err(QuarantineFault::KernelDomainForbidden);
        }
        let q_count = self.quarantined_count_for_stream(stream);
        if q_count == 0 {
            return Ok(QuarantinedFrames::new());
        }
        if q_count > MAX_QUARANTINED_BATCH {
            return Err(QuarantineFault::QuarantineTableFull);
        }
        let active_for_stream = self.pinned_count_for_stream(stream);
        if active_for_stream.saturating_add(q_count) > usize::from(ceiling_pages.get()) {
            return Err(QuarantineFault::StreamCeilingExceeded);
        }
        if self.free_pinned_slots() < q_count {
            return Err(QuarantineFault::PinTableFull);
        }

        let mut rebound = QuarantinedFrames::new();
        for q_slot in &mut self.quarantined {
            if let Some(entry) = *q_slot {
                if entry.stream == stream {
                    let free_p = self
                        .pinned
                        .iter()
                        .position(Option::is_none)
                        .expect("pre-checked free pinned slots");
                    self.pinned[free_p] = Some(DmaPin::new(new_owner, stream, entry.frame));
                    *q_slot = None;
                    rebound
                        .push(entry.frame)
                        .expect("pre-checked QuarantinedFrames batch capacity");
                }
            }
        }
        Ok(rebound)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        if let Some(idx) = self.pinned_slot_of(frame) {
            let pin = self.pinned[idx].expect("verified pinned slot");
            return DmaFrameStatus::Pinned {
                owner: pin.owner,
                stream: pin.stream,
            };
        }
        if let Some(idx) = self.quarantined_slot_of(frame) {
            let entry = self.quarantined[idx].expect("verified quarantined slot");
            return DmaFrameStatus::Quarantined {
                stream: entry.stream,
            };
        }
        DmaFrameStatus::Unpinned
    }
}

/// [`DmaQuarantine`] decorator enforcing `stream.raw() < max_streams` and non-kernel owners.
pub struct BoundedDmaQuarantine<Q> {
    max_streams: u16,
    origin: Q,
}

impl<Q> BoundedDmaQuarantine<Q> {
    /// Code-free constructor capping valid [`DmaStreamId`]s strictly below `max_streams`.
    #[must_use]
    pub const fn new(max_streams: u16, origin: Q) -> Self {
        Self {
            max_streams,
            origin,
        }
    }

    const fn validate_stream(&self, stream: DmaStreamId) -> Result<(), QuarantineFault> {
        if stream.raw() < self.max_streams {
            Ok(())
        } else {
            Err(QuarantineFault::StreamOutOfRange)
        }
    }
}

impl<Q: DmaQuarantine> DmaQuarantine for BoundedDmaQuarantine<Q> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        match command {
            QuarantineCommand::Pin { pin, .. } | QuarantineCommand::Unpin(pin) => {
                if pin.owner == DomainId::KERNEL {
                    return Err(QuarantineFault::KernelDomainForbidden);
                }
                self.validate_stream(pin.stream)?;
            }
            QuarantineCommand::QuarantineIfPinned { .. } => {}
        }
        self.origin.apply(command)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.validate_stream(proof.stream)?;
        self.origin.release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        if new_owner == DomainId::KERNEL {
            return Err(QuarantineFault::KernelDomainForbidden);
        }
        self.validate_stream(stream)?;
        self.origin.rebind_stream(stream, new_owner, ceiling_pages)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.origin.status_of(frame)
    }
}

/// [`DmaQuarantine`] decorator enforcing a global ceiling on simultaneous active DMA pins.
pub struct CappedDmaQuarantine<Q> {
    max_active_pins: usize,
    active_pins: usize,
    origin: Q,
}

impl<Q> CappedDmaQuarantine<Q> {
    /// Primary code-free constructor binding `max_active_pins`, `active_pins`, and `origin`.
    #[must_use]
    pub const fn with_active(max_active_pins: usize, active_pins: usize, origin: Q) -> Self {
        Self {
            max_active_pins,
            active_pins,
            origin,
        }
    }

    /// Secondary constructor starting with `0` active DMA pins under `max_active_pins`.
    #[must_use]
    pub const fn new(max_active_pins: usize, origin: Q) -> Self {
        Self::with_active(max_active_pins, 0, origin)
    }
}

impl<Q: DmaQuarantine> DmaQuarantine for CappedDmaQuarantine<Q> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        if matches!(command, QuarantineCommand::Pin { .. })
            && self.active_pins >= self.max_active_pins
        {
            return Err(QuarantineFault::StreamCeilingExceeded);
        }
        let outcome = self.origin.apply(command)?;
        match outcome {
            QuarantineDisposition::Pinned => self.active_pins += 1,
            QuarantineDisposition::Unpinned | QuarantineDisposition::Quarantined(_) => {
                self.active_pins = self.active_pins.saturating_sub(1);
            }
            QuarantineDisposition::NotDmaActive => {}
        }
        Ok(outcome)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.origin.release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let headroom = self.max_active_pins.saturating_sub(self.active_pins);
        if headroom == 0 {
            return Err(QuarantineFault::StreamCeilingExceeded);
        }
        let effective = NonZeroU16::new(
            ceiling_pages
                .get()
                .min(headroom.min(u16::MAX as usize) as u16),
        )
        .expect("headroom >= 1 and ceiling_pages >= 1");
        let rebound = self.origin.rebind_stream(stream, new_owner, effective)?;
        self.active_pins += rebound.len();
        Ok(rebound)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.origin.status_of(frame)
    }
}

/// [`DmaQuarantine`] decorator that can be sealed against new DMA pins/rebinds while
/// always preserving crash-time quarantine and post-reset reclamation.
pub struct SealedDmaQuarantine<Q> {
    sealed: bool,
    origin: Q,
}

impl<Q> SealedDmaQuarantine<Q> {
    /// Primary code-free constructor binding `sealed` flag and `origin`.
    #[must_use]
    pub const fn with_sealed(sealed: bool, origin: Q) -> Self {
        Self { sealed, origin }
    }

    /// Secondary constructor starting in the unsealed state.
    #[must_use]
    pub const fn new(origin: Q) -> Self {
        Self::with_sealed(false, origin)
    }

    /// Seals this quarantine against future `Pin` and `rebind_stream` operations.
    pub fn seal(&mut self) {
        self.sealed = true;
    }
}

impl<Q: DmaQuarantine> DmaQuarantine for SealedDmaQuarantine<Q> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        if self.sealed && matches!(command, QuarantineCommand::Pin { .. }) {
            return Err(QuarantineFault::QuarantineSealed);
        }
        self.origin.apply(command)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.origin.release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        if self.sealed {
            return Err(QuarantineFault::QuarantineSealed);
        }
        self.origin.rebind_stream(stream, new_owner, ceiling_pages)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.origin.status_of(frame)
    }
}

/// Immutable telemetry snapshot reported by [`CountedDmaQuarantine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuarantineCounts {
    pins: usize,
    unpins: usize,
    quarantined: usize,
    reclaimed: usize,
    rebound: usize,
}

impl QuarantineCounts {
    /// Primary code-free constructor creating a zeroed telemetry snapshot.
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            pins: 0,
            unpins: 0,
            quarantined: 0,
            reclaimed: 0,
            rebound: 0,
        }
    }

    /// Returns total successful DMA frame pins.
    #[must_use]
    pub const fn pins(self) -> usize {
        self.pins
    }

    /// Returns total clean DMA frame unpins.
    #[must_use]
    pub const fn unpins(self) -> usize {
        self.unpins
    }

    /// Returns total frames isolated into quarantine upon driver crash/termination.
    #[must_use]
    pub const fn quarantined(self) -> usize {
        self.quarantined
    }

    /// Returns total quarantined frames reclaimed after verified hardware reset.
    #[must_use]
    pub const fn reclaimed(self) -> usize {
        self.reclaimed
    }

    /// Returns total quarantined frames handed back to restarted driver instances.
    #[must_use]
    pub const fn rebound(self) -> usize {
        self.rebound
    }
}

/// Diagnostic [`DmaQuarantine`] decorator counting pins, unpins, crash quarantines,
/// reset reclamations, and restarted-driver rebinds.
pub struct CountedDmaQuarantine<Q> {
    counts: QuarantineCounts,
    origin: Q,
}

impl<Q> CountedDmaQuarantine<Q> {
    /// Code-free constructor wrapping `origin` with zeroed counters.
    #[must_use]
    pub const fn new(origin: Q) -> Self {
        Self {
            counts: QuarantineCounts::zero(),
            origin,
        }
    }

    /// Returns the immutable [`QuarantineCounts`] snapshot.
    #[must_use]
    pub const fn counts(&self) -> QuarantineCounts {
        self.counts
    }
}

impl<Q: DmaQuarantine> DmaQuarantine for CountedDmaQuarantine<Q> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        let outcome = self.origin.apply(command)?;
        match outcome {
            QuarantineDisposition::Pinned => self.counts.pins += 1,
            QuarantineDisposition::Unpinned => self.counts.unpins += 1,
            QuarantineDisposition::Quarantined(_) => self.counts.quarantined += 1,
            QuarantineDisposition::NotDmaActive => {}
        }
        Ok(outcome)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let drained = self.origin.release_on_reset(proof)?;
        self.counts.reclaimed += drained.len();
        Ok(drained)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let rebound = self
            .origin
            .rebind_stream(stream, new_owner, ceiling_pages)?;
        self.counts.rebound += rebound.len();
        Ok(rebound)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.origin.status_of(frame)
    }
}

/// Diagnostic [`DmaQuarantine`] decorator logging `[DMAQ ]` events onto `console`.
pub struct TracedDmaQuarantine<Q, C> {
    origin: Q,
    console: C,
}

impl<Q, C> TracedDmaQuarantine<Q, C> {
    /// Code-free constructor wrapping `origin` with `[DMAQ ]` diagnostics onto `console`.
    #[must_use]
    pub const fn new(origin: Q, console: C) -> Self {
        Self { origin, console }
    }
}

impl<Q: DmaQuarantine, C: Console> DmaQuarantine for TracedDmaQuarantine<Q, C> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        let outcome = self.origin.apply(command);
        Scribe::new(TaggedConsole::new(&mut self.console, "[DMAQ ] "))
            .inscribe_line(format_args!("{command} -> {outcome:?}"));
        outcome
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let outcome = self.origin.release_on_reset(proof);
        match &outcome {
            Ok(frames) => {
                Scribe::new(TaggedConsole::new(&mut self.console, "[DMAQ ] ")).inscribe_line(
                    format_args!("release_on_reset({proof}) -> Ok({} frames)", frames.len()),
                )
            }
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[DMAQ ] "))
                .inscribe_line(format_args!("release_on_reset({proof}) -> Err({fault:?})")),
        }
        outcome
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let outcome = self.origin.rebind_stream(stream, new_owner, ceiling_pages);
        match &outcome {
            Ok(frames) => Scribe::new(TaggedConsole::new(&mut self.console, "[DMAQ ] "))
                .inscribe_line(format_args!(
                    "rebind(stream={}, dom={}) -> Ok({} frames)",
                    stream.raw(),
                    new_owner.raw(),
                    frames.len()
                )),
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[DMAQ ] "))
                .inscribe_line(format_args!(
                    "rebind(stream={}, dom={}) -> Err({fault:?})",
                    stream.raw(),
                    new_owner.raw()
                )),
        }
        outcome
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.origin.status_of(frame)
    }
}

/// Composed [`DmaQuarantine`] envelope binding [`BoundedDmaQuarantine`], [`CappedDmaQuarantine`],
/// and [`SealedDmaQuarantine`] around `origin`.
pub struct SafeDmaQuarantine<Q> {
    inner: BoundedDmaQuarantine<CappedDmaQuarantine<SealedDmaQuarantine<Q>>>,
}

impl<Q> SafeDmaQuarantine<Q> {
    const fn from_inner(
        inner: BoundedDmaQuarantine<CappedDmaQuarantine<SealedDmaQuarantine<Q>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor composing stream bounds, active-pin cap, and seal control.
    #[must_use]
    pub const fn new(max_streams: u16, max_active_pins: usize, origin: Q) -> Self {
        Self::from_inner(BoundedDmaQuarantine::new(
            max_streams,
            CappedDmaQuarantine::new(max_active_pins, SealedDmaQuarantine::new(origin)),
        ))
    }

    /// Seals this quarantine envelope against future DMA pins and stream rebinds.
    pub fn seal(&mut self) {
        self.inner.origin.origin.seal();
    }
}

impl<Q: DmaQuarantine> DmaQuarantine for SafeDmaQuarantine<Q> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        self.inner.apply(command)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.inner.release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.inner.rebind_stream(stream, new_owner, ceiling_pages)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.inner.status_of(frame)
    }
}

/// First-class deterministic `no_std` fake [`DmaQuarantine`] (`FakeDmaQuarantine`) for unit testing.
pub struct FakeDmaQuarantine<const CAP: usize> {
    inner: TableDmaQuarantine<CAP, CAP, CAP>,
}

impl<const CAP: usize> FakeDmaQuarantine<CAP> {
    /// Code-free constructor creating an empty deterministic fake quarantine of capacity `CAP`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: TableDmaQuarantine::new(),
        }
    }
}

impl<const CAP: usize> Default for FakeDmaQuarantine<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const CAP: usize> DmaQuarantine for FakeDmaQuarantine<CAP> {
    fn apply(
        &mut self,
        command: QuarantineCommand,
    ) -> Result<QuarantineDisposition, QuarantineFault> {
        self.inner.apply(command)
    }

    fn release_on_reset(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.inner.release_on_reset(proof)
    }

    fn rebind_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        self.inner.rebind_stream(stream, new_owner, ceiling_pages)
    }

    fn status_of(&self, frame: FrameAddress) -> DmaFrameStatus {
        self.inner.status_of(frame)
    }
}

/// Page-space extension contract governing DMA frame pinning, post-reset quarantine reclamation,
/// and restarted-driver stream rebinding (`< 5` methods per *Elegant Objects* §3.1).
pub trait DmaFrameGuard {
    /// Pins `pin.frame()` as DMA-active after verifying `pin.owner()` holds `Exclusive` ownership.
    fn pin_dma(&mut self, pin: DmaPin, ceiling_pages: NonZeroU16) -> Result<(), QuarantineFault>;

    /// Unpins `pin.frame()` after clean hardware DMA completion.
    fn unpin_dma(&mut self, pin: DmaPin) -> Result<(), QuarantineFault>;

    /// Reclaims all quarantined physical frames of `proof.stream()` back to the [`crate::FramePool`].
    fn reclaim_quarantined_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault>;

    /// Rebinds all quarantined physical frames of `stream` directly to restarted driver `new_owner`.
    fn rebind_quarantined_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault>;
}

impl<G: DmaFrameGuard + ?Sized> DmaFrameGuard for &mut G {
    fn pin_dma(&mut self, pin: DmaPin, ceiling_pages: NonZeroU16) -> Result<(), QuarantineFault> {
        (**self).pin_dma(pin, ceiling_pages)
    }

    fn unpin_dma(&mut self, pin: DmaPin) -> Result<(), QuarantineFault> {
        (**self).unpin_dma(pin)
    }

    fn reclaim_quarantined_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        (**self).reclaim_quarantined_stream(proof)
    }

    fn rebind_quarantined_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        (**self).rebind_quarantined_stream(stream, new_owner, ceiling_pages)
    }
}

/// [`PageSpace`] decorator enforcing kernel DMA Quarantine (`docs/ARCHITECTURE.md` §6).
///
/// Wraps any [`PageSpace`] (`origin`) and [`DmaQuarantine`] (`quarantine`):
/// - Rejects `Move` / `Freeze` / `ShareFrozen` transitions on DMA-active or quarantined frames
///   with [`OwnershipFault::DmaActive`].
/// - Intercepts [`PageSpace::release_frame`] for DMA-active frames during driver crash/termination,
///   moving physical ownership to [`DomainId::KERNEL`] (withholding the frame from [`crate::FramePool`])
///   and returning [`FrameDisposition::Quarantined`].
/// - Rejects all MMU mapping authorizations for quarantined frames with [`OwnershipFault::AccessForbidden`].
/// - Recycles quarantined frames back to [`crate::FramePool`] strictly upon verified
///   [`DmaFrameGuard::reclaim_quarantined_stream`], or hands them to a restarted driver via
///   [`DmaFrameGuard::rebind_quarantined_stream`].
pub struct DmaGuardedPageSpace<S, Q> {
    origin: S,
    quarantine: Q,
}

impl<S, Q> DmaGuardedPageSpace<S, Q> {
    /// Primary code-free constructor binding `origin` page space and `quarantine` tracker.
    #[must_use]
    pub const fn new(origin: S, quarantine: Q) -> Self {
        Self { origin, quarantine }
    }
}

impl<S: PageSpace, Q: DmaQuarantine> PageSpace for DmaGuardedPageSpace<S, Q> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.origin.allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        if self.quarantine.status_of(frame).is_dma_active() {
            return Err(MemoryFault::Ownership(OwnershipFault::DmaActive));
        }
        self.origin.transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        match self
            .quarantine
            .apply(QuarantineCommand::QuarantineIfPinned {
                owner: caller,
                frame,
            }) {
            Ok(QuarantineDisposition::Quarantined(stream)) => {
                self.origin.transition(
                    frame,
                    OwnershipTransition::Move {
                        from: caller,
                        to: DomainId::KERNEL,
                    },
                )?;
                Ok(FrameDisposition::Quarantined { stream })
            }
            Ok(QuarantineDisposition::NotDmaActive) => self.origin.release_frame(frame, caller),
            Ok(QuarantineDisposition::Pinned | QuarantineDisposition::Unpinned) => {
                unreachable!("QuarantineIfPinned only yields Quarantined or NotDmaActive")
            }
            Err(QuarantineFault::QuarantineTableFull) => Err(MemoryFault::TrackingExhausted),
            Err(QuarantineFault::WrongOwner) => {
                Err(MemoryFault::Ownership(OwnershipFault::WrongDomain))
            }
            Err(_) => Err(MemoryFault::Ownership(OwnershipFault::DmaActive)),
        }
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        if self.quarantine.status_of(frame).is_quarantined() {
            return Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden));
        }
        self.origin.authorize_mapping(frame, domain, access)
    }
}

impl<S: PageSpace, Q: DmaQuarantine> DmaFrameGuard for DmaGuardedPageSpace<S, Q> {
    fn pin_dma(&mut self, pin: DmaPin, ceiling_pages: NonZeroU16) -> Result<(), QuarantineFault> {
        if pin.owner() == DomainId::KERNEL {
            return Err(QuarantineFault::KernelDomainForbidden);
        }
        // Authorizing ReadWrite proves `pin.owner()` currently holds Exclusive ownership
        // (Frozen pages and foreign domains are rejected before touching quarantine state).
        self.origin
            .authorize_mapping(pin.frame(), pin.owner(), PageAccess::ReadWrite)
            .map_err(QuarantineFault::Memory)?;
        self.quarantine
            .apply(QuarantineCommand::Pin { pin, ceiling_pages })
            .map(|_| ())
    }

    fn unpin_dma(&mut self, pin: DmaPin) -> Result<(), QuarantineFault> {
        self.quarantine
            .apply(QuarantineCommand::Unpin(pin))
            .map(|_| ())
    }

    fn reclaim_quarantined_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let drained = self.quarantine.release_on_reset(proof)?;
        for &frame in drained.frames() {
            self.origin
                .release_frame(frame, DomainId::KERNEL)
                .map_err(QuarantineFault::Memory)?;
        }
        Ok(drained)
    }

    fn rebind_quarantined_stream(
        &mut self,
        stream: DmaStreamId,
        new_owner: DomainId,
        ceiling_pages: NonZeroU16,
    ) -> Result<QuarantinedFrames, QuarantineFault> {
        let rebound = self
            .quarantine
            .rebind_stream(stream, new_owner, ceiling_pages)?;
        for &frame in rebound.frames() {
            self.origin
                .transition(
                    frame,
                    OwnershipTransition::Move {
                        from: DomainId::KERNEL,
                        to: new_owner,
                    },
                )
                .map_err(QuarantineFault::Memory)?;
        }
        Ok(rebound)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::frame::{FakeFramePool, FrameFault, FrameSpan};
    use crate::ownership::OwnedPageSpace;

    fn nz16(v: u16) -> NonZeroU16 {
        NonZeroU16::new(v).unwrap()
    }

    fn nz64(v: u64) -> NonZeroU64 {
        NonZeroU64::new(v).unwrap()
    }

    #[test]
    fn dma_guarded_page_space_quarantines_on_crash_and_reclaims_only_after_reset_proof() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 3);
        let mut pool = FakeFramePool::<3>::new();
        pool.seed_span(span);

        let drv = DomainId::new(1);
        let app = DomainId::new(2);
        let stream = DmaStreamId::new(0);

        let mut space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 4>::new(&mut pool),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );

        let normal_frame = space.allocate_exclusive(drv).unwrap();
        let dma_frame = space.allocate_exclusive(drv).unwrap();
        let spare_frame = space.allocate_exclusive(app).unwrap();
        assert_eq!(
            space.allocate_exclusive(app),
            Err(MemoryFault::Pool(FrameFault::Exhausted))
        );

        // Pin dma_frame for active hardware DMA on stream 0:
        let pin = DmaPin::new(drv, stream, dma_frame);
        space.pin_dma(pin, nz16(2)).unwrap();

        // While DMA-active, Move and Freeze are strictly forbidden:
        assert_eq!(
            space.transition(dma_frame, OwnershipTransition::Move { from: drv, to: app }),
            Err(MemoryFault::Ownership(OwnershipFault::DmaActive))
        );
        assert_eq!(
            space.transition(dma_frame, OwnershipTransition::Freeze { owner: drv }),
            Err(MemoryFault::Ownership(OwnershipFault::DmaActive))
        );

        // Frozen frames cannot be pinned for DMA:
        space
            .transition(normal_frame, OwnershipTransition::Freeze { owner: drv })
            .unwrap();
        assert_eq!(
            space.pin_dma(DmaPin::new(drv, stream, normal_frame), nz16(2)),
            Err(QuarantineFault::Memory(MemoryFault::Ownership(
                OwnershipFault::AccessForbidden
            )))
        );

        // Driver crashes: releasing normal_frame recycles it, releasing dma_frame quarantines it!
        assert_eq!(
            space.release_frame(normal_frame, drv),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
        assert_eq!(
            space.release_frame(dma_frame, drv),
            Ok(FrameDisposition::Quarantined { stream })
        );

        // Neither crashed driver nor innocent app can map the quarantined frame:
        assert_eq!(
            space.authorize_mapping(dma_frame, drv, PageAccess::ReadWrite),
            Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
        );
        assert_eq!(
            space.authorize_mapping(dma_frame, app, PageAccess::ReadOnly),
            Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
        );

        // App can acquire the recycled normal_frame, but dma_frame remains withheld from pool:
        assert_eq!(space.allocate_exclusive(app), Ok(normal_frame));
        assert_eq!(
            space.allocate_exclusive(app),
            Err(MemoryFault::Pool(FrameFault::Exhausted))
        );

        // Quarantined frame still counts against stream ceiling (ceiling=1 cannot pin another frame):
        assert_eq!(
            space.pin_dma(DmaPin::new(app, stream, normal_frame), nz16(1)),
            Err(QuarantineFault::StreamCeilingExceeded)
        );

        // After hardware stream reset proof (epoch 1), dma_frame is reclaimed into the pool:
        let proof1 = StreamResetProof::new(stream, nz64(1));
        let reclaimed = space.reclaim_quarantined_stream(proof1).unwrap();
        assert_eq!(reclaimed.frames(), &[dma_frame]);

        // Replaying the same or older reset epoch is rejected:
        assert_eq!(
            space.reclaim_quarantined_stream(proof1),
            Err(QuarantineFault::StaleResetProof)
        );

        // Now dma_frame is safely back in the pool and allocatable:
        assert_eq!(space.allocate_exclusive(app), Ok(dma_frame));
        assert_eq!(
            space.release_frame(spare_frame, app),
            Ok(FrameDisposition::ReclaimedExclusive)
        );
    }

    #[test]
    fn rebind_quarantined_stream_hands_frames_to_restarted_driver_without_exposing_to_pool() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x6000_0000).unwrap(), 2);
        let mut pool = FakeFramePool::<2>::new();
        pool.seed_span(span);

        let drv_v1 = DomainId::new(1);
        let drv_v2 = DomainId::new(3);
        let bystander = DomainId::new(2);
        let stream = DmaStreamId::new(1);

        let mut space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 4>::new(&mut pool),
            FakeDmaQuarantine::<8>::new(),
        );

        let f0 = space.allocate_exclusive(drv_v1).unwrap();
        let f1 = space.allocate_exclusive(drv_v1).unwrap();
        space
            .pin_dma(DmaPin::new(drv_v1, stream, f0), nz16(2))
            .unwrap();
        space
            .pin_dma(DmaPin::new(drv_v1, stream, f1), nz16(2))
            .unwrap();

        // Driver v1 crashes -> both frames quarantined:
        assert_eq!(
            space.release_frame(f0, drv_v1),
            Ok(FrameDisposition::Quarantined { stream })
        );
        assert_eq!(
            space.release_frame(f1, drv_v1),
            Ok(FrameDisposition::Quarantined { stream })
        );

        // Pool is completely empty for bystanders:
        assert_eq!(
            space.allocate_exclusive(bystander),
            Err(MemoryFault::Pool(FrameFault::Exhausted))
        );

        // Rebind rejects insufficient ceiling before mutating anything:
        assert_eq!(
            space.rebind_quarantined_stream(stream, drv_v2, nz16(1)),
            Err(QuarantineFault::StreamCeilingExceeded)
        );

        // Restarted driver v2 reclaims its 2 quarantined buffers directly:
        let rebound = space
            .rebind_quarantined_stream(stream, drv_v2, nz16(2))
            .unwrap();
        assert_eq!(rebound.frames(), &[f0, f1]);

        // drv_v2 now owns both frames and they remain DMA-active until drv_v2 unpins them:
        assert_eq!(
            space.authorize_mapping(f0, drv_v2, PageAccess::ReadWrite),
            Ok(())
        );
        assert_eq!(
            space.authorize_mapping(f0, bystander, PageAccess::ReadOnly),
            Err(MemoryFault::Ownership(OwnershipFault::AccessForbidden))
        );
        space.unpin_dma(DmaPin::new(drv_v2, stream, f0)).unwrap();
        space.unpin_dma(DmaPin::new(drv_v2, stream, f1)).unwrap();
        assert_eq!(
            space.release_frame(f0, drv_v2),
            Ok(FrameDisposition::ReclaimedExclusive)
        );
        assert_eq!(
            space.release_frame(f1, drv_v2),
            Ok(FrameDisposition::ReclaimedExclusive)
        );
    }

    #[test]
    fn safe_counted_and_traced_quarantine_decorators_compose_and_enforce_bounds_cap_and_seal() {
        let mut log = FakeConsole::<1024>::new();
        let mut counted = CountedDmaQuarantine::new(SafeDmaQuarantine::new(
            2,
            1,
            TableDmaQuarantine::<4, 4>::new(),
        ));

        let drv = DomainId::new(1);
        let s0 = DmaStreamId::new(0);
        let s_oob = DmaStreamId::new(2);
        let f0 = FrameAddress::from_aligned(0x7000_0000).unwrap();
        let f1 = FrameAddress::from_aligned(0x7000_1000).unwrap();

        {
            let mut quarantine = TracedDmaQuarantine::new(&mut counted, &mut log);

            // Out-of-bounds stream and kernel domain rejected by BoundedDmaQuarantine:
            assert_eq!(
                quarantine.apply(QuarantineCommand::Pin {
                    pin: DmaPin::new(drv, s_oob, f0),
                    ceiling_pages: nz16(2),
                }),
                Err(QuarantineFault::StreamOutOfRange)
            );
            assert_eq!(
                quarantine.apply(QuarantineCommand::Pin {
                    pin: DmaPin::new(DomainId::KERNEL, s0, f0),
                    ceiling_pages: nz16(2),
                }),
                Err(QuarantineFault::KernelDomainForbidden)
            );

            // Pin f0 succeeds; global active cap of 1 blocks pinning f1:
            assert_eq!(
                quarantine.apply(QuarantineCommand::Pin {
                    pin: DmaPin::new(drv, s0, f0),
                    ceiling_pages: nz16(2),
                }),
                Ok(QuarantineDisposition::Pinned)
            );
            assert_eq!(
                quarantine.apply(QuarantineCommand::Pin {
                    pin: DmaPin::new(drv, s0, f1),
                    ceiling_pages: nz16(2),
                }),
                Err(QuarantineFault::StreamCeilingExceeded)
            );

            // Clean crash-quarantine -> reset flow on counted/traced stack:
            assert_eq!(
                quarantine.apply(QuarantineCommand::QuarantineIfPinned {
                    owner: drv,
                    frame: f0,
                }),
                Ok(QuarantineDisposition::Quarantined(s0))
            );
            assert_eq!(
                quarantine
                    .release_on_reset(StreamResetProof::new(s0, nz64(1)))
                    .unwrap()
                    .frames(),
                &[f0]
            );
        }

        // Seal blocks new pins, but still allows crash quarantine and reset reclamation:
        let mut sealed = SafeDmaQuarantine::new(2, 2, TableDmaQuarantine::<4, 4>::new());
        sealed
            .apply(QuarantineCommand::Pin {
                pin: DmaPin::new(drv, s0, f0),
                ceiling_pages: nz16(2),
            })
            .unwrap();
        sealed.seal();
        assert_eq!(
            sealed.apply(QuarantineCommand::Pin {
                pin: DmaPin::new(drv, s0, f1),
                ceiling_pages: nz16(2),
            }),
            Err(QuarantineFault::QuarantineSealed)
        );
        assert_eq!(
            sealed.apply(QuarantineCommand::QuarantineIfPinned {
                owner: drv,
                frame: f0,
            }),
            Ok(QuarantineDisposition::Quarantined(s0))
        );
        assert_eq!(
            sealed.rebind_stream(s0, DomainId::new(2), nz16(2)),
            Err(QuarantineFault::QuarantineSealed)
        );
        assert_eq!(
            sealed
                .release_on_reset(StreamResetProof::new(s0, nz64(1)))
                .unwrap()
                .frames(),
            &[f0]
        );

        let counts = counted.counts();
        assert_eq!(counts.pins(), 1);
        assert_eq!(counts.unpins(), 0);
        assert_eq!(counts.quarantined(), 1);
        assert_eq!(counts.reclaimed(), 1);
        assert_eq!(counts.rebound(), 0);

        let rendered = log.text().unwrap();
        assert!(rendered.contains("[DMAQ ] pin("));
        assert!(rendered.contains("[DMAQ ] release_on_reset("));
    }
}
