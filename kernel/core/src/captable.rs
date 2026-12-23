use core::fmt;
use core::num::NonZeroU16;

use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{
    CapSlot, CapTransfer, DomainId, FrameAddress, IrqLine, MonotonicClock, PageAccess, VirtualPage,
};
use crate::frame::FrameSpan;
use crate::mmu::{Mmu, PageMapping};
use crate::ownership::{FrameDisposition, MemoryFault, OwnershipTransition, PageSpace};
use crate::platform::{KernelIntent, Platform, PlatformFault};
use crate::reaction::TimeSource;
use crate::timer::TimerQuantum;

/// Unforgeable kernel IPC endpoint identifier referenced exclusively via [`ChannelCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EndpointId {
    raw: u32,
}

impl EndpointId {
    /// Code-free constructor wrapping a kernel endpoint identifier.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self { raw }
    }

    /// Returns the numeric endpoint identifier for kernel table indexing.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.raw
    }
}

impl fmt::Display for EndpointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ep={}", self.raw)
    }
}

/// Monotonic session epoch stamp enabling O(1) revocation of ephemeral [`ChannelCap`]s
/// (for example microphone/camera broker sessions in `docs/ARCHITECTURE.md` §7.5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RevocationEpoch {
    raw: u32,
}

impl RevocationEpoch {
    /// Initial generation (`0`) assigned to newly created endpoints.
    pub const INITIAL: Self = Self { raw: 0 };

    /// Code-free constructor wrapping an explicit epoch counter.
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self { raw }
    }

    /// Returns the next monotonic generation, saturating at [`u32::MAX`].
    #[must_use]
    pub const fn next(self) -> Self {
        Self {
            raw: self.raw.saturating_add(1),
        }
    }

    /// Returns the raw generation number.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.raw
    }
}

/// Controlled SoC or IOMMU DMA channel/stream identifier gated by [`DmaCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DmaStreamId {
    raw: u16,
}

impl DmaStreamId {
    /// Code-free constructor wrapping a hardware DMA stream identifier.
    #[must_use]
    pub const fn new(raw: u16) -> Self {
        Self { raw }
    }

    /// Returns the numeric hardware stream identifier.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.raw
    }
}

/// Ownership mode of a [`PageCap`] enforcing Badger OS's `1 Writer XOR N Readers` memory law.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageRights {
    /// Mutable single-owner page (`&mut Page`), mappable `ReadWrite` or `ReadOnly`.
    Exclusive,
    /// Immutable shared page (`&Page`), mappable `ReadOnly` or `ReadExecute` (`W^X`).
    Frozen,
}

impl PageRights {
    #[must_use]
    const fn permits_access(self, access: PageAccess) -> bool {
        match self {
            Self::Exclusive => matches!(access, PageAccess::ReadWrite | PageAccess::ReadOnly),
            Self::Frozen => matches!(access, PageAccess::ReadOnly | PageAccess::ReadExecute),
        }
    }
}

impl fmt::Display for PageRights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exclusive => f.write_str("Exclusive"),
            Self::Frozen => f.write_str("Frozen"),
        }
    }
}

/// Capability 1 (`PageCap`): unforgeable ownership handle for a 4 KiB physical memory page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageCap {
    frame: FrameAddress,
    rights: PageRights,
}

impl PageCap {
    /// Primary code-free constructor binding `frame` and `rights`.
    #[must_use]
    pub const fn new(frame: FrameAddress, rights: PageRights) -> Self {
        Self { frame, rights }
    }

    /// Secondary constructor creating an [`PageRights::Exclusive`] page capability.
    #[must_use]
    pub const fn exclusive(frame: FrameAddress) -> Self {
        Self::new(frame, PageRights::Exclusive)
    }

    /// Secondary constructor creating an immutable [`PageRights::Frozen`] page capability.
    #[must_use]
    pub const fn frozen(frame: FrameAddress) -> Self {
        Self::new(frame, PageRights::Frozen)
    }

    /// Returns a [`PageRights::Frozen`] projection of this page capability.
    #[must_use]
    pub const fn into_frozen(self) -> Self {
        Self::frozen(self.frame)
    }

    /// Returns the underlying 4 KiB-aligned [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }

    /// Returns the [`PageRights`] (`Exclusive` vs `Frozen`) held by this capability.
    #[must_use]
    pub const fn rights(self) -> PageRights {
        self.rights
    }
}

impl fmt::Display for PageCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Page({:#x}, {})", self.frame.raw(), self.rights)
    }
}

/// Directional IPC permissions carried by a [`ChannelCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelRights {
    /// Permission strictly to transmit messages to the endpoint.
    SendOnly,
    /// Permission strictly to receive messages from the endpoint.
    ReceiveOnly,
    /// Full duplex permission to both send and receive on the endpoint.
    Bidirectional,
}

impl ChannelRights {
    /// Returns `true` when `self` includes send authority.
    #[must_use]
    pub const fn can_send(self) -> bool {
        matches!(self, Self::SendOnly | Self::Bidirectional)
    }

    /// Returns `true` when `self` includes receive authority.
    #[must_use]
    pub const fn can_receive(self) -> bool {
        matches!(self, Self::ReceiveOnly | Self::Bidirectional)
    }

    /// Returns `true` if attenuating `self -> target` never escalates authority.
    #[must_use]
    pub const fn can_attenuate_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::Bidirectional, _)
                | (Self::SendOnly, Self::SendOnly)
                | (Self::ReceiveOnly, Self::ReceiveOnly)
        )
    }
}

impl fmt::Display for ChannelRights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SendOnly => f.write_str("send"),
            Self::ReceiveOnly => f.write_str("recv"),
            Self::Bidirectional => f.write_str("send+recv"),
        }
    }
}

/// Capability 2 (`ChannelCap`): unforgeable permission to communicate over an IPC endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelCap {
    endpoint: EndpointId,
    rights: ChannelRights,
    epoch: RevocationEpoch,
}

impl ChannelCap {
    /// Primary code-free constructor binding `endpoint`, `rights`, and `epoch`.
    #[must_use]
    pub const fn with_epoch(
        endpoint: EndpointId,
        rights: ChannelRights,
        epoch: RevocationEpoch,
    ) -> Self {
        Self {
            endpoint,
            rights,
            epoch,
        }
    }

    /// Secondary constructor starting at [`RevocationEpoch::INITIAL`].
    #[must_use]
    pub const fn new(endpoint: EndpointId, rights: ChannelRights) -> Self {
        Self::with_epoch(endpoint, rights, RevocationEpoch::INITIAL)
    }

    /// Produces a monotonically attenuated copy with `target_rights`, rejecting privilege escalation.
    pub const fn attenuate(self, target_rights: ChannelRights) -> Result<Self, CapFault> {
        if self.rights.can_attenuate_to(target_rights) {
            Ok(Self::with_epoch(self.endpoint, target_rights, self.epoch))
        } else {
            Err(CapFault::PrivilegeEscalation)
        }
    }

    /// Verifies that this capability possesses at least `required` [`ChannelRights`] (*Tell, Don't Ask*).
    pub const fn verify_rights(self, required: ChannelRights) -> Result<(), CapFault> {
        if self.rights.can_attenuate_to(required) {
            Ok(())
        } else {
            Err(CapFault::InsufficientRights)
        }
    }

    /// Returns the target [`EndpointId`].
    #[must_use]
    pub const fn endpoint(self) -> EndpointId {
        self.endpoint
    }

    /// Returns the bound [`RevocationEpoch`].
    #[must_use]
    pub const fn epoch(self) -> RevocationEpoch {
        self.epoch
    }
}

impl fmt::Display for ChannelCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Channel({}, {}, epoch={})",
            self.endpoint,
            self.rights,
            self.epoch.raw()
        )
    }
}

/// Capability 3 (`MmioCap`): permission to map the exact MMIO register frame(s) of one peripheral.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MmioCap {
    aperture: FrameSpan,
}

impl MmioCap {
    /// Constructs an [`MmioCap`] if and only if `aperture` covers at least one 4 KiB MMIO frame.
    #[must_use]
    pub const fn new(aperture: FrameSpan) -> Option<Self> {
        if aperture.count() > 0 {
            Some(Self { aperture })
        } else {
            None
        }
    }

    /// Returns `true` when `frame` falls strictly within this peripheral's MMIO [`FrameSpan`].
    #[must_use]
    pub const fn contains(self, frame: FrameAddress) -> bool {
        self.aperture.contains(frame)
    }

    /// Resolves the `frame_offset`-th 4 KiB MMIO [`FrameAddress`] inside this peripheral aperture.
    #[must_use]
    pub const fn frame_at(self, frame_offset: usize) -> Option<FrameAddress> {
        self.aperture.frame_at(frame_offset)
    }
}

impl fmt::Display for MmioCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Mmio({})", self.aperture)
    }
}

/// Capability 4 (`IrqCap`): permission to wait for and acknowledge a single hardware [`IrqLine`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqCap {
    line: IrqLine,
}

impl IrqCap {
    /// Code-free constructor binding `line`.
    #[must_use]
    pub const fn new(line: IrqLine) -> Self {
        Self { line }
    }

    /// Returns the bound hardware [`IrqLine`].
    #[must_use]
    pub const fn line(self) -> IrqLine {
        self.line
    }
}

impl fmt::Display for IrqCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Irq({})", self.line.raw())
    }
}

/// Capability 5 (`DmaCap`): permission to perform controlled DMA transfers on `stream`
/// across at most `ceiling_pages` owned DMA frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaCap {
    stream: DmaStreamId,
    ceiling_pages: NonZeroU16,
}

impl DmaCap {
    /// Code-free constructor binding `stream` and `ceiling_pages`.
    #[must_use]
    pub const fn new(stream: DmaStreamId, ceiling_pages: NonZeroU16) -> Self {
        Self {
            stream,
            ceiling_pages,
        }
    }

    /// Produces a monotonically narrowed [`DmaCap`] with `lower_ceiling <= self.ceiling_pages`.
    pub const fn attenuate(self, lower_ceiling: NonZeroU16) -> Result<Self, CapFault> {
        if lower_ceiling.get() <= self.ceiling_pages.get() {
            Ok(Self::new(self.stream, lower_ceiling))
        } else {
            Err(CapFault::PrivilegeEscalation)
        }
    }

    /// Returns the bound hardware [`DmaStreamId`].
    #[must_use]
    pub const fn stream(self) -> DmaStreamId {
        self.stream
    }

    /// Returns the maximum simultaneous DMA-active pages permitted on this stream.
    #[must_use]
    pub const fn ceiling_pages(self) -> NonZeroU16 {
        self.ceiling_pages
    }
}

impl fmt::Display for DmaCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Dma(stream={}, max_pages={})",
            self.stream.raw(),
            self.ceiling_pages.get()
        )
    }
}

/// Clock and alarm permissions carried by a [`TimerCap`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerRights {
    /// Read monotonic uptime only (cannot reprogram timer deadlines).
    ReadClock,
    /// Read monotonic uptime and arm timer alarms with `quantum >= min_quantum`.
    ArmAndRead,
}

impl TimerRights {
    #[must_use]
    const fn can_attenuate_to(self, target: Self) -> bool {
        matches!(
            (self, target),
            (Self::ArmAndRead, _) | (Self::ReadClock, Self::ReadClock)
        )
    }
}

impl fmt::Display for TimerRights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadClock => f.write_str("read"),
            Self::ArmAndRead => f.write_str("arm+read"),
        }
    }
}

/// Capability 6 (`TimerCap`): mediates clock reads and timer alarms (`docs/ARCHITECTURE.md` §3.6).
///
/// Pure computation/decoder processes omit `TimerCap`, neutralizing timing side-channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerCap {
    rights: TimerRights,
    min_quantum: TimerQuantum,
}

impl TimerCap {
    /// Code-free primary constructor binding `rights` and `min_quantum`.
    #[must_use]
    pub const fn new(rights: TimerRights, min_quantum: TimerQuantum) -> Self {
        Self {
            rights,
            min_quantum,
        }
    }

    /// Produces a monotonically attenuated [`TimerCap`] (`target_rights` <= `self.rights`
    /// and `stricter_floor >= self.min_quantum`).
    pub const fn attenuate(
        self,
        target_rights: TimerRights,
        stricter_floor: TimerQuantum,
    ) -> Result<Self, CapFault> {
        if self.rights.can_attenuate_to(target_rights)
            && stricter_floor.nanos().get() >= self.min_quantum.nanos().get()
        {
            Ok(Self::new(target_rights, stricter_floor))
        } else {
            Err(CapFault::PrivilegeEscalation)
        }
    }
}

impl fmt::Display for TimerCap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Timer({}, floor={})", self.rights, self.min_quantum)
    }
}

/// Discriminant classification of the 6 Badger OS core capabilities for [`SandboxProfile`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapKind {
    Page,
    Channel,
    Mmio,
    Irq,
    Dma,
    Timer,
}

impl CapKind {
    const fn bit(self) -> u8 {
        match self {
            Self::Page => 1 << 0,
            Self::Channel => 1 << 1,
            Self::Mmio => 1 << 2,
            Self::Irq => 1 << 3,
            Self::Dma => 1 << 4,
            Self::Timer => 1 << 5,
        }
    }
}

/// Least-privilege capability-kind admission profile enforced by [`KindFilteredCapTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SandboxProfile {
    allowed_mask: u8,
}

impl SandboxProfile {
    /// Deterministic pure-computation / media-decoder sandbox (`PageCap` + `ChannelCap` only;
    /// zero `TimerCap`, `MmioCap`, `IrqCap`, or `DmaCap`).
    pub const PURE_COMPUTATION: Self = Self {
        allowed_mask: CapKind::Page.bit() | CapKind::Channel.bit(),
    };

    /// Standard user-space application sandbox (`PageCap` + `ChannelCap` + `TimerCap`;
    /// zero raw hardware `MmioCap`, `IrqCap`, or `DmaCap`).
    pub const APPLICATION: Self = Self {
        allowed_mask: Self::PURE_COMPUTATION.allowed_mask | CapKind::Timer.bit(),
    };

    /// Isolated MMIO + IRQ peripheral driver sandbox (e.g. PL011 UART, GPIO, I2C, SPI; no `DmaCap`).
    pub const MMIO_DRIVER: Self = Self {
        allowed_mask: Self::APPLICATION.allowed_mask | CapKind::Mmio.bit() | CapKind::Irq.bit(),
    };

    /// Full user-space DMA device driver / root capability manager profile (all 6 capability kinds).
    pub const DMA_DRIVER: Self = Self {
        allowed_mask: Self::MMIO_DRIVER.allowed_mask | CapKind::Dma.bit(),
    };

    /// Returns a new profile additionally permitting `kind`.
    #[must_use]
    pub const fn with_kind(self, kind: CapKind) -> Self {
        Self {
            allowed_mask: self.allowed_mask | kind.bit(),
        }
    }

    /// Returns `true` when `kind` is permitted inside this sandbox profile.
    #[must_use]
    pub const fn permits(self, kind: CapKind) -> bool {
        (self.allowed_mask & kind.bit()) != 0
    }
}

/// High-level operation requirement verified against a [`Capability`] (*Tell, Don't Ask*).
///
/// Confines `Capability` variant matching to [`Capability::satisfies`] and exposes
/// [`Self::verify_in`] directly on the domain object without procedural free functions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapRequirement {
    /// Authorize mapping RAM `frame` with `W^X` `access`.
    MapRam {
        frame: FrameAddress,
        access: PageAccess,
    },
    /// Authorize mapping non-cacheable peripheral MMIO `frame` (`PageAccess::DeviceMmio`).
    MapMmio { frame: FrameAddress },
    /// Authorize sending an IPC message to `endpoint`.
    SendIpc { endpoint: EndpointId },
    /// Authorize receiving an IPC message from `endpoint`.
    ReceiveIpc { endpoint: EndpointId },
    /// Authorize waiting on or acknowledging hardware interrupt `line`.
    HandleIrq { line: IrqLine },
    /// Authorize submitting a DMA transfer on `stream` spanning `pages` frames.
    SubmitDma {
        stream: DmaStreamId,
        pages: NonZeroU16,
    },
    /// Authorize reading the monotonic kernel clock.
    ReadClock,
    /// Authorize arming a timer with interval `quantum`.
    ArmTimer { quantum: TimerQuantum },
}

impl CapRequirement {
    /// Resolves `slot` inside `table` and verifies that the capability satisfies `self`.
    pub fn verify_in<T: CapTable + ?Sized>(self, table: &T, slot: CapSlot) -> Result<(), CapFault> {
        table.resolve(slot)?.satisfies(self)
    }
}

/// Unified unforgeable kernel capability stored inside a per-process [`CapTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Physical 4 KiB memory page ownership (`Exclusive` or `Frozen`).
    Page(PageCap),
    /// IPC endpoint communication authority.
    Channel(ChannelCap),
    /// Peripheral MMIO register frame mapping authority.
    Mmio(MmioCap),
    /// Hardware interrupt wait/acknowledge authority.
    Irq(IrqCap),
    /// Controlled DMA channel/stream submission authority.
    Dma(DmaCap),
    /// Monotonic clock and timer alarm authority.
    Timer(TimerCap),
}

impl Capability {
    /// Returns the coarse [`CapKind`] classification of this capability.
    #[must_use]
    pub const fn kind(self) -> CapKind {
        match self {
            Self::Page(_) => CapKind::Page,
            Self::Channel(_) => CapKind::Channel,
            Self::Mmio(_) => CapKind::Mmio,
            Self::Irq(_) => CapKind::Irq,
            Self::Dma(_) => CapKind::Dma,
            Self::Timer(_) => CapKind::Timer,
        }
    }

    /// Verifies that `self` authorizes `requirement` (*Tell, Don't Ask*).
    pub const fn satisfies(self, requirement: CapRequirement) -> Result<(), CapFault> {
        match (self, requirement) {
            (Self::Page(cap), CapRequirement::MapRam { frame, access }) => {
                if cap.frame.raw() == frame.raw() && cap.rights.permits_access(access) {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Mmio(cap), CapRequirement::MapMmio { frame }) => {
                if cap.contains(frame) {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Channel(cap), CapRequirement::SendIpc { endpoint }) => {
                if cap.endpoint.raw() == endpoint.raw() && cap.rights.can_send() {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Channel(cap), CapRequirement::ReceiveIpc { endpoint }) => {
                if cap.endpoint.raw() == endpoint.raw() && cap.rights.can_receive() {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Irq(cap), CapRequirement::HandleIrq { line }) => {
                if cap.line.raw() == line.raw() {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Dma(cap), CapRequirement::SubmitDma { stream, pages }) => {
                if cap.stream.raw() == stream.raw() && pages.get() <= cap.ceiling_pages.get() {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            (Self::Timer(_), CapRequirement::ReadClock) => Ok(()),
            (Self::Timer(cap), CapRequirement::ArmTimer { quantum }) => {
                if matches!(cap.rights, TimerRights::ArmAndRead)
                    && quantum.nanos().get() >= cap.min_quantum.nanos().get()
                {
                    Ok(())
                } else {
                    Err(CapFault::InsufficientRights)
                }
            }
            _ => Err(CapFault::WrongCapabilityKind),
        }
    }

    /// Resolves the authorized RAM [`FrameAddress`] when `self` is a [`PageCap`] permitting `access`.
    pub const fn authorize_ram_map(self, access: PageAccess) -> Result<FrameAddress, CapFault> {
        match self {
            Self::Page(cap) if cap.rights.permits_access(access) => Ok(cap.frame),
            Self::Page(_) => Err(CapFault::InsufficientRights),
            _ => Err(CapFault::WrongCapabilityKind),
        }
    }

    /// Resolves the `frame_offset`-th MMIO [`FrameAddress`] when `self` is an [`MmioCap`].
    pub const fn authorize_mmio_map(self, frame_offset: usize) -> Result<FrameAddress, CapFault> {
        match self {
            Self::Mmio(cap) => match cap.frame_at(frame_offset) {
                Some(frame) => Ok(frame),
                None => Err(CapFault::InsufficientRights),
            },
            _ => Err(CapFault::WrongCapabilityKind),
        }
    }

    /// Resolves the bound hardware [`IrqLine`] when `self` is an [`IrqCap`].
    pub const fn authorize_irq(self) -> Result<IrqLine, CapFault> {
        match self {
            Self::Irq(cap) => Ok(cap.line),
            _ => Err(CapFault::WrongCapabilityKind),
        }
    }

    /// Resolves the authorized [`DmaCap`] if this capability is a [`Self::Dma`] (*Tell, Don't Ask*).
    pub const fn authorize_dma(self) -> Result<DmaCap, CapFault> {
        match self {
            Self::Dma(cap) => Ok(cap),
            _ => Err(CapFault::WrongCapabilityKind),
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Page(c) => fmt::Display::fmt(&c, f),
            Self::Channel(c) => fmt::Display::fmt(&c, f),
            Self::Mmio(c) => fmt::Display::fmt(&c, f),
            Self::Irq(c) => fmt::Display::fmt(&c, f),
            Self::Dma(c) => fmt::Display::fmt(&c, f),
            Self::Timer(c) => fmt::Display::fmt(&c, f),
        }
    }
}

/// Failure reason returned by a [`CapTable`], [`DomainCapMmu`], or [`CapExchange`] operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapFault {
    /// Local [`CapSlot`] index exceeds this table's configured capacity.
    SlotOutOfBounds,
    /// Referenced [`CapSlot`] currently holds `None`.
    EmptySlot,
    /// Table has no free `None` slots remaining to grant a new capability.
    TableFull,
    /// Active capability count reached the limit enforced by [`QuotaCapTable`].
    QuotaExceeded,
    /// Capability kind is forbidden by this domain's [`SandboxProfile`] ([`KindFilteredCapTable`]).
    KindForbidden,
    /// Capability table has been frozen by [`SealedCapTable`].
    TableSealed,
    /// Session [`ChannelCap`] epoch has been invalidated by [`RevocableCapTable`].
    Revoked,
    /// `CapTransfer::Freeze` targeted a non-page capability (`Mmio`, `Irq`, `Dma`, `Channel`, `Timer`).
    FreezeUnsupported,
    /// Attempted to widen rights during capability attenuation.
    PrivilegeEscalation,
    /// Capability kind does not match the requested [`CapRequirement`].
    WrongCapabilityKind,
    /// Capability targets a different resource or lacks required permissions.
    InsufficientRights,
    /// Cross-domain [`CapExchange`] attempted to transfer from a domain to itself.
    SelfTransferForbidden,
    /// Underlying [`PageSpace`] rejected the frame allocation, transition, or release.
    Memory(MemoryFault),
    /// Underlying [`Platform`] or [`Mmu`] rejected applying the authorized operation.
    Platform(PlatformFault),
}

/// Per-process unforgeable capability table contract (`docs/ARCHITECTURE.md` §3).
///
/// Contains strictly 4 methods (`< 5` per *Elegant Objects* §3.1) and composes with
/// [`SlotBoundedCapTable`], [`QuotaCapTable`], [`KindFilteredCapTable`],
/// [`FrozenOnlyCapTable`], [`RevocableCapTable`], [`SealedCapTable`],
/// [`CountedCapTable`], [`TracedCapTable`], and [`SafeCapTable`].
pub trait CapTable {
    /// Allocates a free local [`CapSlot`], stores `cap`, and returns the assigned handle.
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault>;

    /// Resolves `slot` strictly within this process's table without ambient authority.
    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault>;

    /// Atomically removes (`Option::take`) and returns the capability at `slot`.
    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault>;

    /// Freezes a [`PageCap`] at `slot` in-place (`Exclusive -> Frozen` or `Frozen -> Frozen`)
    /// and returns the resulting [`PageRights::Frozen`] [`PageCap`].
    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault>;
}

impl<T: CapTable + ?Sized> CapTable for &mut T {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        (**self).grant(cap)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        (**self).resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        (**self).revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        (**self).freeze_slot(slot)
    }
}

/// Fixed-capacity `no_std` `[Option<Capability>; MAX_CAPS]` kernel capability table.
pub struct ArrayCapTable<const MAX_CAPS: usize> {
    slots: [Option<Capability>; MAX_CAPS],
    occupied: usize,
}

impl<const MAX_CAPS: usize> ArrayCapTable<MAX_CAPS> {
    /// Code-free constructor creating an empty capability table (`0` ambient authority).
    #[must_use]
    pub const fn new() -> Self {
        assert!(
            MAX_CAPS <= (u16::MAX as usize),
            "MAX_CAPS must fit in CapSlot (u16)"
        );
        Self {
            slots: [None; MAX_CAPS],
            occupied: 0,
        }
    }

    /// Returns the number of currently populated capability slots.
    #[must_use]
    pub const fn occupied_count(&self) -> usize {
        self.occupied
    }
}

impl<const MAX_CAPS: usize> Default for ArrayCapTable<MAX_CAPS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_CAPS: usize> CapTable for ArrayCapTable<MAX_CAPS> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        let idx = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(CapFault::TableFull)?;
        self.slots[idx] = Some(cap);
        self.occupied += 1;
        Ok(CapSlot::new(idx as u16))
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        let cell = self
            .slots
            .get(slot.index() as usize)
            .ok_or(CapFault::SlotOutOfBounds)?;
        cell.ok_or(CapFault::EmptySlot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        let cell = self
            .slots
            .get_mut(slot.index() as usize)
            .ok_or(CapFault::SlotOutOfBounds)?;
        let removed = cell.take().ok_or(CapFault::EmptySlot)?;
        self.occupied -= 1;
        Ok(removed)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        let cell = self
            .slots
            .get_mut(slot.index() as usize)
            .ok_or(CapFault::SlotOutOfBounds)?;
        match cell {
            Some(Capability::Page(page_cap)) => {
                let frozen = page_cap.into_frozen();
                *cell = Some(Capability::Page(frozen));
                Ok(frozen)
            }
            Some(_) => Err(CapFault::FreezeUnsupported),
            None => Err(CapFault::EmptySlot),
        }
    }
}

/// Decorator bounding addressable [`CapSlot`] indices to `0..slot_ceiling` around `origin`.
pub struct SlotBoundedCapTable<T> {
    slot_ceiling: u16,
    origin: T,
}

impl<T> SlotBoundedCapTable<T> {
    /// Code-free constructor restricting `origin` to slot indices `< slot_ceiling`.
    pub const fn new(slot_ceiling: u16, origin: T) -> Self {
        Self {
            slot_ceiling,
            origin,
        }
    }

    const fn check_slot(&self, slot: CapSlot) -> Result<(), CapFault> {
        if slot.index() < self.slot_ceiling {
            Ok(())
        } else {
            Err(CapFault::SlotOutOfBounds)
        }
    }
}

impl<T: CapTable> CapTable for SlotBoundedCapTable<T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        let slot = self.origin.grant(cap)?;
        if slot.index() < self.slot_ceiling {
            Ok(slot)
        } else {
            let _ = self.origin.revoke(slot);
            Err(CapFault::TableFull)
        }
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.check_slot(slot)?;
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.check_slot(slot)?;
        self.origin.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.check_slot(slot)?;
        self.origin.freeze_slot(slot)
    }
}

/// Decorator enforcing an active-capability quota (`<= max_active`) around `origin`.
pub struct QuotaCapTable<T> {
    max_active: u16,
    active: u16,
    origin: T,
}

impl<T> QuotaCapTable<T> {
    const fn with_active(max_active: u16, active: u16, origin: T) -> Self {
        Self {
            max_active,
            active,
            origin,
        }
    }

    /// Secondary code-free constructor capping `origin` to at most `max_active` live handles.
    pub const fn new(max_active: u16, origin: T) -> Self {
        Self::with_active(max_active, 0, origin)
    }
}

impl<T: CapTable> CapTable for QuotaCapTable<T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        if self.active >= self.max_active {
            return Err(CapFault::QuotaExceeded);
        }
        let slot = self.origin.grant(cap)?;
        self.active += 1;
        Ok(slot)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        let removed = self.origin.revoke(slot)?;
        self.active = self.active.saturating_sub(1);
        Ok(removed)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.origin.freeze_slot(slot)
    }
}

/// Security decorator confining `origin` strictly to capabilities permitted by [`SandboxProfile`].
///
/// Guarantees that pure-computation decoders cannot acquire `TimerCap` and unprivileged
/// applications can never acquire `MmioCap`, `IrqCap`, or `DmaCap` even via IPC transfer.
pub struct KindFilteredCapTable<T> {
    profile: SandboxProfile,
    origin: T,
}

impl<T> KindFilteredCapTable<T> {
    /// Code-free constructor enforcing `profile` admission rules around `origin`.
    pub const fn new(profile: SandboxProfile, origin: T) -> Self {
        Self { profile, origin }
    }
}

impl<T: CapTable> CapTable for KindFilteredCapTable<T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        if !self.profile.permits(cap.kind()) {
            return Err(CapFault::KindForbidden);
        }
        self.origin.grant(cap)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.origin.freeze_slot(slot)
    }
}

/// Security decorator rejecting any mutable [`PageRights::Exclusive`] [`PageCap`] grant,
/// confining a realm strictly to immutable [`PageRights::Frozen`] memory pages.
pub struct FrozenOnlyCapTable<T> {
    origin: T,
}

impl<T> FrozenOnlyCapTable<T> {
    /// Code-free constructor rejecting `Exclusive` page capabilities around `origin`.
    pub const fn new(origin: T) -> Self {
        Self { origin }
    }
}

impl<T: CapTable> CapTable for FrozenOnlyCapTable<T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        if let Capability::Page(page_cap) = cap {
            if page_cap.rights() == PageRights::Exclusive {
                return Err(CapFault::InsufficientRights);
            }
        }
        self.origin.grant(cap)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.origin.freeze_slot(slot)
    }
}

/// Single-method read-only lookup contract querying active [`RevocationEpoch`] generations.
pub trait EpochLookup {
    /// Returns the active [`RevocationEpoch`] for `endpoint`.
    fn current_epoch(&self, endpoint: EndpointId) -> RevocationEpoch;
}

impl<E: EpochLookup + ?Sized> EpochLookup for &E {
    fn current_epoch(&self, endpoint: EndpointId) -> RevocationEpoch {
        (**self).current_epoch(endpoint)
    }
}

#[derive(Clone, Copy)]
struct EndpointEpochRecord {
    endpoint: EndpointId,
    epoch: RevocationEpoch,
}

/// Fixed-capacity `no_std` [`EpochLookup`] registry backing revocable session capabilities.
pub struct EpochRegistry<const MAX_ENDPOINTS: usize> {
    entries: [EndpointEpochRecord; MAX_ENDPOINTS],
    len: usize,
}

impl<const MAX_ENDPOINTS: usize> EpochRegistry<MAX_ENDPOINTS> {
    /// Code-free constructor creating an all-initial (`epoch = 0`) registry.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: [EndpointEpochRecord {
                endpoint: EndpointId::new(0),
                epoch: RevocationEpoch::INITIAL,
            }; MAX_ENDPOINTS],
            len: 0,
        }
    }

    /// Advances `endpoint`'s generation, instantly invalidating older session [`ChannelCap`]s.
    pub fn bump_epoch(&mut self, endpoint: EndpointId) -> RevocationEpoch {
        if let Some(idx) = self.slot_of(endpoint) {
            let next = self.entries[idx].epoch.next();
            self.entries[idx].epoch = next;
            return next;
        }
        assert!(
            self.len < MAX_ENDPOINTS,
            "EpochRegistry endpoint table exhausted"
        );
        let next = RevocationEpoch::INITIAL.next();
        self.entries[self.len] = EndpointEpochRecord {
            endpoint,
            epoch: next,
        };
        self.len += 1;
        next
    }

    fn slot_of(&self, endpoint: EndpointId) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|rec| rec.endpoint == endpoint)
    }
}

impl<const MAX_ENDPOINTS: usize> Default for EpochRegistry<MAX_ENDPOINTS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_ENDPOINTS: usize> EpochLookup for EpochRegistry<MAX_ENDPOINTS> {
    fn current_epoch(&self, endpoint: EndpointId) -> RevocationEpoch {
        self.slot_of(endpoint)
            .map_or(RevocationEpoch::INITIAL, |idx| self.entries[idx].epoch)
    }
}

/// Decorator enforcing instant O(1) session revocation on [`ChannelCap`] resolutions
/// (`docs/ARCHITECTURE.md` §7.5 Media/Sensor Broker cut-off).
pub struct RevocableCapTable<T, E> {
    epochs: E,
    origin: T,
}

impl<T, E> RevocableCapTable<T, E> {
    /// Code-free constructor binding `epochs` and `origin`.
    pub const fn new(epochs: E, origin: T) -> Self {
        Self { epochs, origin }
    }
}

impl<T: CapTable, E: EpochLookup> CapTable for RevocableCapTable<T, E> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        self.origin.grant(cap)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        let cap = self.origin.resolve(slot)?;
        if let Capability::Channel(ch) = cap {
            if ch.epoch() != self.epochs.current_epoch(ch.endpoint()) {
                return Err(CapFault::Revoked);
            }
        }
        Ok(cap)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.origin.freeze_slot(slot)
    }
}

/// Structural decorator freezing `grant`, `revoke`, and `freeze_slot` mutations once a
/// static worker's capability manifest has been populated.
pub struct SealedCapTable<T> {
    origin: T,
}

impl<T> SealedCapTable<T> {
    /// Code-free constructor sealing mutations on `origin`.
    pub const fn new(origin: T) -> Self {
        Self { origin }
    }
}

impl<T: CapTable> CapTable for SealedCapTable<T> {
    fn grant(&mut self, _cap: Capability) -> Result<CapSlot, CapFault> {
        Err(CapFault::TableSealed)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, _slot: CapSlot) -> Result<Capability, CapFault> {
        Err(CapFault::TableSealed)
    }

    fn freeze_slot(&mut self, _slot: CapSlot) -> Result<PageCap, CapFault> {
        Err(CapFault::TableSealed)
    }
}

/// Decorator tallying successful [`CapTable::grant`] operations into an external `tally`.
pub struct CountedCapTable<'a, T> {
    tally: &'a mut usize,
    origin: T,
}

impl<'a, T> CountedCapTable<'a, T> {
    /// Code-free constructor incrementing `tally` on each successful `grant`.
    pub const fn new(tally: &'a mut usize, origin: T) -> Self {
        Self { tally, origin }
    }
}

impl<T: CapTable> CapTable for CountedCapTable<'_, T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        let slot = self.origin.grant(cap)?;
        *self.tally = self.tally.saturating_add(1);
        Ok(slot)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.origin.freeze_slot(slot)
    }
}

/// Diagnostic [`CapTable`] decorator logging `grant`, `revoke`, and `freeze_slot` onto `console`.
pub struct TracedCapTable<T, C> {
    origin: T,
    console: C,
}

impl<T, C> TracedCapTable<T, C> {
    /// Code-free constructor wrapping `origin` with `[CAP  ]` logs onto `console`.
    pub const fn new(origin: T, console: C) -> Self {
        Self { origin, console }
    }
}

impl<T: CapTable, C: Console> CapTable for TracedCapTable<T, C> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        let outcome = self.origin.grant(cap);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CAP  ] "))
            .inscribe_line(format_args!("grant({cap}) -> {outcome:?}"));
        outcome
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.origin.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        let outcome = self.origin.revoke(slot);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CAP  ] "))
            .inscribe_line(format_args!("revoke(slot={}) -> {outcome:?}", slot.index()));
        outcome
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        let outcome = self.origin.freeze_slot(slot);
        Scribe::new(TaggedConsole::new(&mut self.console, "[CAP  ] "))
            .inscribe_line(format_args!("freeze(slot={}) -> {outcome:?}", slot.index()));
        outcome
    }
}

/// Envelope combining [`KindFilteredCapTable`], [`QuotaCapTable`], and [`SlotBoundedCapTable`]
/// around a raw [`CapTable`].
pub struct SafeCapTable<T> {
    inner: KindFilteredCapTable<QuotaCapTable<SlotBoundedCapTable<T>>>,
}

impl<T> SafeCapTable<T> {
    const fn from_inner(
        inner: KindFilteredCapTable<QuotaCapTable<SlotBoundedCapTable<T>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary constructor guarding `raw` with `profile`, `max_active` quota, and `slot_ceiling`.
    pub const fn new(profile: SandboxProfile, max_active: u16, slot_ceiling: u16, raw: T) -> Self {
        Self::from_inner(KindFilteredCapTable::new(
            profile,
            QuotaCapTable::new(max_active, SlotBoundedCapTable::new(slot_ceiling, raw)),
        ))
    }
}

impl<T: CapTable> CapTable for SafeCapTable<T> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        self.inner.grant(cap)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.inner.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.inner.revoke(slot)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.inner.freeze_slot(slot)
    }
}

/// Capability-mediated MMU bridge mapping local [`CapSlot`] handles (`PageCap` / `MmioCap`)
/// into `domain`'s virtual address space without exposing raw physical addresses to user space.
pub struct DomainCapMmu<'a, T, M> {
    domain: DomainId,
    caps: &'a T,
    mmu: &'a mut M,
}

impl<'a, T, M> DomainCapMmu<'a, T, M> {
    /// Code-free constructor binding `domain`, its `caps` table, and target `mmu`.
    pub const fn new(domain: DomainId, caps: &'a T, mmu: &'a mut M) -> Self {
        Self { domain, caps, mmu }
    }
}

impl<T: CapTable, M: Mmu> DomainCapMmu<'_, T, M> {
    /// Installs a `W^X` RAM mapping at `vpage` using the [`PageCap`] stored in `slot`.
    pub fn map_page_slot(
        &mut self,
        slot: CapSlot,
        vpage: VirtualPage,
        access: PageAccess,
    ) -> Result<(), CapFault> {
        let frame = self.caps.resolve(slot)?.authorize_ram_map(access)?;
        self.mmu
            .map(PageMapping::new(self.domain, vpage, frame, access))
            .map_err(CapFault::Platform)
    }

    /// Installs a `DeviceMmio` mapping at `vpage` for the `frame_offset`-th frame of `slot`'s [`MmioCap`].
    pub fn map_mmio_slot(
        &mut self,
        slot: CapSlot,
        frame_offset: usize,
        vpage: VirtualPage,
    ) -> Result<(), CapFault> {
        let frame = self.caps.resolve(slot)?.authorize_mmio_map(frame_offset)?;
        self.mmu
            .map(PageMapping::new(
                self.domain,
                vpage,
                frame,
                PageAccess::DeviceMmio,
            ))
            .map_err(CapFault::Platform)
    }

    /// Removes the virtual translation at `vpage` inside `self.domain`.
    pub fn unmap_page(&mut self, vpage: VirtualPage) -> Result<(), CapFault> {
        self.mmu
            .unmap(self.domain, vpage)
            .map_err(CapFault::Platform)
    }
}

/// Capability-gated [`Platform`] portal translating unforgeable [`CapSlot`] handles
/// (`PageCap`, `MmioCap`, `IrqCap`, `TimerCap`) into verified [`KernelIntent`]s and clock reads.
pub struct DomainCapPortal<'a, T, P> {
    domain: DomainId,
    caps: &'a T,
    platform: &'a mut P,
}

impl<'a, T, P> DomainCapPortal<'a, T, P> {
    /// Code-free constructor binding `domain`, its `caps` table, and target `platform`.
    pub const fn new(domain: DomainId, caps: &'a T, platform: &'a mut P) -> Self {
        Self {
            domain,
            caps,
            platform,
        }
    }
}

impl<T: CapTable, P: Platform> DomainCapPortal<'_, T, P> {
    /// Maps a `PageCap` held at `slot` into `vpage` with `access` via [`KernelIntent::MapPage`].
    pub fn map_page_slot(
        &mut self,
        slot: CapSlot,
        vpage: VirtualPage,
        access: PageAccess,
    ) -> Result<(), CapFault> {
        let frame = self.caps.resolve(slot)?.authorize_ram_map(access)?;
        self.platform
            .apply(KernelIntent::MapPage {
                domain: self.domain,
                page: vpage,
                frame,
                access,
            })
            .map_err(CapFault::Platform)
    }

    /// Maps the `frame_offset`-th MMIO frame of `slot`'s [`MmioCap`] via [`KernelIntent::MapPage`].
    pub fn map_mmio_slot(
        &mut self,
        slot: CapSlot,
        frame_offset: usize,
        vpage: VirtualPage,
    ) -> Result<(), CapFault> {
        let frame = self.caps.resolve(slot)?.authorize_mmio_map(frame_offset)?;
        self.platform
            .apply(KernelIntent::MapPage {
                domain: self.domain,
                page: vpage,
                frame,
                access: PageAccess::DeviceMmio,
            })
            .map_err(CapFault::Platform)
    }

    /// Completes EOI via [`KernelIntent::AcknowledgeIrq`] strictly for the [`IrqCap`] at `slot`.
    pub fn acknowledge_irq_slot(&mut self, slot: CapSlot) -> Result<(), CapFault> {
        let line = self.caps.resolve(slot)?.authorize_irq()?;
        self.platform
            .apply(KernelIntent::AcknowledgeIrq(line))
            .map_err(CapFault::Platform)
    }

    /// Arms the timer at `quantum` via [`KernelIntent::ArmTimer`] if authorized by `slot`'s [`TimerCap`].
    pub fn arm_timer_slot(&mut self, slot: CapSlot, quantum: TimerQuantum) -> Result<(), CapFault> {
        CapRequirement::ArmTimer { quantum }.verify_in(self.caps, slot)?;
        self.platform
            .apply(KernelIntent::ArmTimer(quantum))
            .map_err(CapFault::Platform)
    }

    /// Reads monotonic kernel uptime from `clock` strictly when `slot` holds a valid [`TimerCap`].
    pub fn read_uptime<K: TimeSource>(
        &self,
        slot: CapSlot,
        clock: &K,
    ) -> Result<MonotonicClock, CapFault> {
        CapRequirement::ReadClock.verify_in(self.caps, slot)?;
        Ok(clock.uptime())
    }
}

/// Cohesive pairing of a [`DomainId`] and its mutable [`CapTable`] for [`CapExchange`] operations.
pub struct DomainRealm<'a, T> {
    domain: DomainId,
    caps: &'a mut T,
}

impl<'a, T> DomainRealm<'a, T> {
    /// Code-free constructor binding `domain` and `caps`.
    pub const fn new(domain: DomainId, caps: &'a mut T) -> Self {
        Self { domain, caps }
    }
}

/// Cohesive result of [`CapExchange::allocate_page`], replacing anonymous tuples.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocatedPageCap {
    slot: CapSlot,
    frame: FrameAddress,
}

impl AllocatedPageCap {
    /// Code-free constructor binding `slot` and `frame`.
    #[must_use]
    pub const fn new(slot: CapSlot, frame: FrameAddress) -> Self {
        Self { slot, frame }
    }

    /// Returns the assigned local [`CapSlot`] handle.
    #[must_use]
    pub const fn slot(self) -> CapSlot {
        self.slot
    }

    /// Returns the underlying physical [`FrameAddress`].
    #[must_use]
    pub const fn frame(self) -> FrameAddress {
        self.frame
    }
}

/// Outcome of a cross-domain [`CapExchange::transfer`] accompanying an IPC message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferOutcome {
    /// Register-only IPC (`CapTransfer::None`); no capability slots were modified.
    NoTransfer,
    /// Capability moved or frozen into `receiver_slot` of the destination `CapTable`.
    Delivered { receiver_slot: CapSlot },
}

/// Outcome of revoking a slot via [`CapExchange::revoke_and_release`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevokeDisposition {
    /// Revoked a non-page capability (`Channel`, `Mmio`, `Irq`, `Dma`, `Timer`).
    Detached(Capability),
    /// Revoked a [`PageCap`] and updated [`PageSpace`] (`Retained`, `ReclaimedExclusive`, or `ReclaimedFrozen`).
    PageReleased {
        frame: FrameAddress,
        disposition: FrameDisposition,
    },
}

/// Transactional coordinator synchronizing [`CapTable`] operations (`allocate_page`,
/// `CapTransfer::Move`, `CapTransfer::Freeze`, and `revoke_and_release`) with [`PageSpace`].
///
/// Guarantees rollback safety: if destination `CapTable` admission, quota, or [`PageSpace`]
/// transitions fail, zero capabilities are lost and zero physical frames leak.
pub struct CapExchange<'a, S> {
    space: &'a mut S,
}

impl<'a, S> CapExchange<'a, S> {
    /// Code-free constructor binding `space`.
    pub const fn new(space: &'a mut S) -> Self {
        Self { space }
    }
}

impl<S: PageSpace> CapExchange<'_, S> {
    /// Allocates an `Exclusive` frame in [`PageSpace`] for `realm` and grants its [`PageCap`],
    /// automatically releasing the frame back to [`PageSpace`] if `realm`'s `CapTable` rejects it.
    pub fn allocate_page<T: CapTable>(
        &mut self,
        realm: DomainRealm<'_, T>,
    ) -> Result<AllocatedPageCap, CapFault> {
        let frame = self
            .space
            .allocate_exclusive(realm.domain)
            .map_err(CapFault::Memory)?;
        match realm
            .caps
            .grant(Capability::Page(PageCap::exclusive(frame)))
        {
            Ok(slot) => Ok(AllocatedPageCap::new(slot, frame)),
            Err(fault) => {
                let _ = self.space.release_frame(frame, realm.domain);
                Err(fault)
            }
        }
    }

    /// Executes `directive` (`None`, `Move`, or `Freeze`) atomically from `sender` to `receiver`.
    pub fn transfer<A: CapTable, B: CapTable>(
        &mut self,
        sender: DomainRealm<'_, A>,
        receiver: DomainRealm<'_, B>,
        directive: CapTransfer,
    ) -> Result<TransferOutcome, CapFault> {
        if sender.domain == receiver.domain {
            return Err(CapFault::SelfTransferForbidden);
        }

        match directive {
            CapTransfer::None => Ok(TransferOutcome::NoTransfer),
            CapTransfer::Move(src_slot) => {
                let cap = sender.caps.resolve(src_slot)?;
                let dst_slot = receiver.caps.grant(cap)?;

                if let Capability::Page(page_cap) = cap {
                    if page_cap.rights() == PageRights::Exclusive {
                        if let Err(mem_fault) = self.space.transition(
                            page_cap.frame(),
                            OwnershipTransition::Move {
                                from: sender.domain,
                                to: receiver.domain,
                            },
                        ) {
                            let _ = receiver.caps.revoke(dst_slot);
                            return Err(CapFault::Memory(mem_fault));
                        }
                    }
                }

                sender
                    .caps
                    .revoke(src_slot)
                    .expect("verified source slot disappeared during atomic Move");
                Ok(TransferOutcome::Delivered {
                    receiver_slot: dst_slot,
                })
            }
            CapTransfer::Freeze(src_slot) => {
                let Capability::Page(page_cap) = sender.caps.resolve(src_slot)? else {
                    return Err(CapFault::FreezeUnsupported);
                };

                let frozen = page_cap.into_frozen();
                let dst_slot = receiver.caps.grant(Capability::Page(frozen))?;

                match page_cap.rights() {
                    PageRights::Exclusive => {
                        if let Err(mem_fault) = self.space.transition(
                            page_cap.frame(),
                            OwnershipTransition::Freeze {
                                owner: sender.domain,
                            },
                        ) {
                            let _ = receiver.caps.revoke(dst_slot);
                            return Err(CapFault::Memory(mem_fault));
                        }
                        if let Err(mem_fault) = self
                            .space
                            .transition(page_cap.frame(), OwnershipTransition::ShareFrozen)
                        {
                            let _ = receiver.caps.revoke(dst_slot);
                            let _ = sender.caps.freeze_slot(src_slot);
                            return Err(CapFault::Memory(mem_fault));
                        }
                    }
                    PageRights::Frozen => {
                        if let Err(mem_fault) = self
                            .space
                            .transition(page_cap.frame(), OwnershipTransition::ShareFrozen)
                        {
                            let _ = receiver.caps.revoke(dst_slot);
                            return Err(CapFault::Memory(mem_fault));
                        }
                    }
                }

                sender
                    .caps
                    .freeze_slot(src_slot)
                    .expect("verified PageCap slot disappeared during atomic Freeze");
                Ok(TransferOutcome::Delivered {
                    receiver_slot: dst_slot,
                })
            }
        }
    }

    /// Revokes `slot` from `realm` and, if it held a [`PageCap`], releases `realm`'s hold in [`PageSpace`].
    pub fn revoke_and_release<T: CapTable>(
        &mut self,
        realm: DomainRealm<'_, T>,
        slot: CapSlot,
    ) -> Result<RevokeDisposition, CapFault> {
        let cap = realm.caps.resolve(slot)?;
        if let Capability::Page(page_cap) = cap {
            let disposition = self
                .space
                .release_frame(page_cap.frame(), realm.domain)
                .map_err(CapFault::Memory)?;
            realm
                .caps
                .revoke(slot)
                .expect("verified PageCap slot disappeared during revoke_and_release");
            Ok(RevokeDisposition::PageReleased {
                frame: page_cap.frame(),
                disposition,
            })
        } else {
            let removed = realm.caps.revoke(slot)?;
            Ok(RevokeDisposition::Detached(removed))
        }
    }
}

/// Cohesive grant/revocation tally inside [`FakeCapTable`].
struct CapTally {
    grants: usize,
    revocations: usize,
}

impl CapTally {
    const fn new() -> Self {
        Self {
            grants: 0,
            revocations: 0,
        }
    }
}

/// First-class deterministic `no_std` fake [`CapTable`] (`FakeCapTable`) for unit testing.
pub struct FakeCapTable<const MAX_CAPS: usize> {
    inner: ArrayCapTable<MAX_CAPS>,
    tally: CapTally,
}

impl<const MAX_CAPS: usize> FakeCapTable<MAX_CAPS> {
    /// Code-free constructor creating an empty fake capability table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: ArrayCapTable::new(),
            tally: CapTally::new(),
        }
    }

    /// Returns the number of currently occupied capability slots.
    #[must_use]
    pub const fn occupied_count(&self) -> usize {
        self.inner.occupied_count()
    }

    /// Returns the total count of successful [`CapTable::grant`] calls observed.
    #[must_use]
    pub const fn grant_count(&self) -> usize {
        self.tally.grants
    }

    /// Returns the total count of successful [`CapTable::revoke`] calls observed.
    #[must_use]
    pub const fn revocation_count(&self) -> usize {
        self.tally.revocations
    }
}

impl<const MAX_CAPS: usize> Default for FakeCapTable<MAX_CAPS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_CAPS: usize> CapTable for FakeCapTable<MAX_CAPS> {
    fn grant(&mut self, cap: Capability) -> Result<CapSlot, CapFault> {
        let slot = self.inner.grant(cap)?;
        self.tally.grants += 1;
        Ok(slot)
    }

    fn resolve(&self, slot: CapSlot) -> Result<Capability, CapFault> {
        self.inner.resolve(slot)
    }

    fn revoke(&mut self, slot: CapSlot) -> Result<Capability, CapFault> {
        let removed = self.inner.revoke(slot)?;
        self.tally.revocations += 1;
        Ok(removed)
    }

    fn freeze_slot(&mut self, slot: CapSlot) -> Result<PageCap, CapFault> {
        self.inner.freeze_slot(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::FakeConsole;
    use crate::frame::{FakeFramePool, FrameFault};
    use crate::mmu::{AliasGuardedMmu, FakeMmu, SafeMmu};
    use crate::ownership::{DomainQuotaPageSpace, OwnedPageSpace};

    #[test]
    fn all_six_core_capabilities_enforce_least_privilege_and_monotonic_attenuation() {
        let ram_frame = FrameAddress::from_aligned(0x4000_0000).unwrap();
        let mmio_base = FrameAddress::from_aligned(0x0900_0000).unwrap();
        let foreign_mmio = FrameAddress::from_aligned(0x0901_0000).unwrap();

        let mut raw = FakeCapTable::<16>::new();

        let page_slot = raw
            .grant(Capability::Page(PageCap::exclusive(ram_frame)))
            .unwrap();
        let chan_cap = ChannelCap::new(EndpointId::new(7), ChannelRights::Bidirectional);
        let send_only = chan_cap.attenuate(ChannelRights::SendOnly).unwrap();
        assert_eq!(
            send_only.attenuate(ChannelRights::Bidirectional),
            Err(CapFault::PrivilegeEscalation)
        );
        let chan_slot = raw.grant(Capability::Channel(send_only)).unwrap();

        let mmio_cap = MmioCap::new(FrameSpan::new(mmio_base, 1)).unwrap();
        let mmio_slot = raw.grant(Capability::Mmio(mmio_cap)).unwrap();

        let irq_slot = raw
            .grant(Capability::Irq(IrqCap::new(IrqLine::new(33))))
            .unwrap();

        let dma_cap = DmaCap::new(DmaStreamId::new(2), NonZeroU16::new(8).unwrap());
        let narrowed_dma = dma_cap.attenuate(NonZeroU16::new(4).unwrap()).unwrap();
        assert_eq!(
            narrowed_dma.attenuate(NonZeroU16::new(5).unwrap()),
            Err(CapFault::PrivilegeEscalation)
        );
        let dma_slot = raw.grant(Capability::Dma(narrowed_dma)).unwrap();

        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let timer_cap = TimerCap::new(TimerRights::ArmAndRead, ten_ms);
        let timer_slot = raw.grant(Capability::Timer(timer_cap)).unwrap();

        // 1. PageCap: Exclusive permits ReadWrite, forbids ReadExecute (`W^X`) & foreign frames:
        assert_eq!(
            CapRequirement::MapRam {
                frame: ram_frame,
                access: PageAccess::ReadWrite
            }
            .verify_in(&raw, page_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::MapRam {
                frame: ram_frame,
                access: PageAccess::ReadExecute
            }
            .verify_in(&raw, page_slot),
            Err(CapFault::InsufficientRights)
        );

        // 2. Attenuated SendOnly ChannelCap permits SendIpc, rejects ReceiveIpc:
        assert_eq!(
            CapRequirement::SendIpc {
                endpoint: EndpointId::new(7)
            }
            .verify_in(&raw, chan_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::ReceiveIpc {
                endpoint: EndpointId::new(7)
            }
            .verify_in(&raw, chan_slot),
            Err(CapFault::InsufficientRights)
        );

        // 3. MmioCap confines driver strictly to its 4 KiB peripheral frame:
        assert_eq!(
            CapRequirement::MapMmio { frame: mmio_base }.verify_in(&raw, mmio_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::MapMmio {
                frame: foreign_mmio
            }
            .verify_in(&raw, mmio_slot),
            Err(CapFault::InsufficientRights)
        );
        assert_eq!(raw.freeze_slot(mmio_slot), Err(CapFault::FreezeUnsupported));

        // 4. IrqCap confines driver strictly to IRQ 33:
        assert_eq!(
            CapRequirement::HandleIrq {
                line: IrqLine::new(33)
            }
            .verify_in(&raw, irq_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::HandleIrq {
                line: IrqLine::new(30)
            }
            .verify_in(&raw, irq_slot),
            Err(CapFault::InsufficientRights)
        );

        // 5. DmaCap enforces stream ID and attenuated page ceiling (<= 4):
        assert_eq!(
            CapRequirement::SubmitDma {
                stream: DmaStreamId::new(2),
                pages: NonZeroU16::new(4).unwrap()
            }
            .verify_in(&raw, dma_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::SubmitDma {
                stream: DmaStreamId::new(2),
                pages: NonZeroU16::new(5).unwrap()
            }
            .verify_in(&raw, dma_slot),
            Err(CapFault::InsufficientRights)
        );

        // 6. TimerCap enforces minimum quantum floor and rejects forged cross-kind requests:
        assert_eq!(
            CapRequirement::ReadClock.verify_in(&raw, timer_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::ArmTimer {
                quantum: TimerQuantum::from_millis(20).unwrap()
            }
            .verify_in(&raw, timer_slot),
            Ok(())
        );
        assert_eq!(
            CapRequirement::ArmTimer {
                quantum: TimerQuantum::from_millis(5).unwrap()
            }
            .verify_in(&raw, timer_slot),
            Err(CapFault::InsufficientRights)
        );
        assert_eq!(
            CapRequirement::ReadClock.verify_in(&raw, page_slot),
            Err(CapFault::WrongCapabilityKind)
        );
        assert_eq!(raw.resolve(CapSlot::new(15)), Err(CapFault::EmptySlot));
        assert_eq!(
            raw.resolve(CapSlot::new(99)),
            Err(CapFault::SlotOutOfBounds)
        );
    }

    #[test]
    fn safe_frozen_only_revocable_sealed_counted_and_traced_captable_decorators_compose() {
        let mut epochs = EpochRegistry::<4>::new();
        let mic_ep = EndpointId::new(42);
        let initial_epoch = epochs.current_epoch(mic_ep);

        let mut raw = ArrayCapTable::<8>::new();
        let mut log = FakeConsole::<512>::new();
        let mut granted_count = 0_usize;

        let session_slot = {
            let mut safe_table =
                SafeCapTable::new(SandboxProfile::PURE_COMPUTATION, 2, 4, &mut raw);
            let mut traced = TracedCapTable::new(&mut safe_table as &mut dyn CapTable, &mut log);
            let mut frozen_only = FrozenOnlyCapTable::new(&mut traced as &mut dyn CapTable);
            let mut safe =
                CountedCapTable::new(&mut granted_count, &mut frozen_only as &mut dyn CapTable);

            // PURE_COMPUTATION profile rejects TimerCap at the CapTable boundary:
            let timer_cap = Capability::Timer(TimerCap::new(
                TimerRights::ReadClock,
                TimerQuantum::from_millis(10).unwrap(),
            ));
            assert_eq!(safe.grant(timer_cap), Err(CapFault::KindForbidden));

            // FrozenOnlyCapTable rejects writable Exclusive PageCap in previewer realm:
            let rw_frame = FrameAddress::from_aligned(0x4000_0000).unwrap();
            assert_eq!(
                safe.grant(Capability::Page(PageCap::exclusive(rw_frame))),
                Err(CapFault::InsufficientRights)
            );

            // Admits ChannelCap + Frozen PageCap up to quota=2:
            let s0 = safe
                .grant(Capability::Channel(ChannelCap::with_epoch(
                    mic_ep,
                    ChannelRights::ReceiveOnly,
                    initial_epoch,
                )))
                .unwrap();
            let _s1 = safe
                .grant(Capability::Page(PageCap::frozen(rw_frame)))
                .unwrap();
            assert_eq!(
                safe.grant(Capability::Channel(ChannelCap::new(
                    EndpointId::new(1),
                    ChannelRights::SendOnly
                ))),
                Err(CapFault::QuotaExceeded)
            );
            assert_eq!(
                safe.resolve(CapSlot::new(5)),
                Err(CapFault::SlotOutOfBounds)
            );
            s0
        };
        assert_eq!(granted_count, 2);

        // Session is live before revocation, and SealedCapTable blocks runtime mutations:
        {
            let mut sealed = SealedCapTable::new(RevocableCapTable::new(&epochs, &mut raw));
            assert_eq!(
                CapRequirement::ReceiveIpc { endpoint: mic_ep }.verify_in(&sealed, session_slot),
                Ok(())
            );
            assert_eq!(sealed.revoke(session_slot), Err(CapFault::TableSealed));
        }

        // Bumping endpoint epoch in Media Broker severs session capability in O(1):
        epochs.bump_epoch(mic_ep);
        {
            let revocable = RevocableCapTable::new(&epochs, &mut raw);
            assert_eq!(revocable.resolve(session_slot), Err(CapFault::Revoked));
        }

        let rendered = log.text().unwrap();
        assert!(rendered.contains("[CAP  ] grant(Timer("));
        assert!(rendered.contains("Err(KindForbidden)"));
    }

    #[test]
    fn cap_exchange_and_domain_cap_mmu_enforce_zero_copy_move_freeze_and_mmio_bounds() {
        let span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 4);
        let mut pool = FakeFramePool::<4>::new();
        pool.seed_span(span);

        let dom_a = DomainId::new(1);
        let dom_b = DomainId::new(2);
        let dom_c = DomainId::new(3);

        let mut space =
            DomainQuotaPageSpace::<_, 4>::new(1, OwnedPageSpace::<_, 4>::new(&mut pool));
        let mut caps_a =
            SafeCapTable::new(SandboxProfile::MMIO_DRIVER, 8, 8, ArrayCapTable::<8>::new());
        let mut caps_b = SafeCapTable::new(
            SandboxProfile::PURE_COMPUTATION,
            8,
            8,
            ArrayCapTable::<8>::new(),
        );
        let mut caps_c =
            SafeCapTable::new(SandboxProfile::APPLICATION, 1, 8, ArrayCapTable::<8>::new());

        let mut raw_mmu = FakeMmu::<16>::new();
        let mut mmu = AliasGuardedMmu::<_, 16>::new(SafeMmu::new(
            8,
            0x0000_ffff_ffff_f000,
            0xffff_0000_0000_0000,
            &mut raw_mmu,
        ));

        let vpage = VirtualPage::from_aligned(0x0040_0000).unwrap();
        let mmio_vpage = VirtualPage::from_aligned(0x0080_0000).unwrap();

        let (slot_a, frame) = {
            let mut exchange = CapExchange::new(&mut space);
            let allocated = exchange
                .allocate_page(DomainRealm::new(dom_a, &mut caps_a))
                .unwrap();

            // Failed Move into quota-full dom_c rolls back cleanly without losing allocated.slot():
            let fill_c = exchange
                .allocate_page(DomainRealm::new(dom_c, &mut caps_c))
                .unwrap();
            assert_eq!(
                exchange.transfer(
                    DomainRealm::new(dom_a, &mut caps_a),
                    DomainRealm::new(dom_c, &mut caps_c),
                    CapTransfer::Move(allocated.slot()),
                ),
                Err(CapFault::QuotaExceeded)
            );
            exchange
                .revoke_and_release(DomainRealm::new(dom_c, &mut caps_c), fill_c.slot())
                .unwrap();

            // Failed Move into RAM-quota-full dom_b also rolls back receiver CapTable slot:
            let mut caps_b_temp = SafeCapTable::new(
                SandboxProfile::PURE_COMPUTATION,
                8,
                8,
                ArrayCapTable::<8>::new(),
            );
            let fill_b = exchange
                .allocate_page(DomainRealm::new(dom_b, &mut caps_b_temp))
                .unwrap();
            assert_eq!(
                exchange.transfer(
                    DomainRealm::new(dom_a, &mut caps_a),
                    DomainRealm::new(dom_b, &mut caps_b_temp),
                    CapTransfer::Move(allocated.slot()),
                ),
                Err(CapFault::Memory(MemoryFault::Pool(
                    FrameFault::QuotaExceeded
                )))
            );
            assert_eq!(
                caps_b_temp.resolve(CapSlot::new(1)),
                Err(CapFault::EmptySlot)
            );
            exchange
                .revoke_and_release(DomainRealm::new(dom_b, &mut caps_b_temp), fill_b.slot())
                .unwrap();

            (allocated.slot(), allocated.frame())
        };

        // DomainCapMmu maps slot_a in dom_a and maps MmioCap strictly within bounds:
        let uart_mmio = MmioCap::new(FrameSpan::new(
            FrameAddress::from_aligned(0x0900_0000).unwrap(),
            1,
        ))
        .unwrap();
        let uart_slot = caps_a.grant(Capability::Mmio(uart_mmio)).unwrap();
        {
            let mut dom_a_mmu = DomainCapMmu::new(dom_a, &caps_a, &mut mmu);
            dom_a_mmu
                .map_page_slot(slot_a, vpage, PageAccess::ReadWrite)
                .unwrap();
            dom_a_mmu.map_mmio_slot(uart_slot, 0, mmio_vpage).unwrap();
            assert_eq!(
                dom_a_mmu.map_mmio_slot(uart_slot, 1, mmio_vpage),
                Err(CapFault::InsufficientRights)
            );
            dom_a_mmu.unmap_page(vpage).unwrap();
            dom_a_mmu.unmap_page(mmio_vpage).unwrap();
        }

        // Zero-copy Move dom_a -> dom_b, then Freeze dom_b -> dom_a, then map Frozen in both:
        let (slot_b, frozen_slot_a) = {
            let mut exchange = CapExchange::new(&mut space);
            let TransferOutcome::Delivered {
                receiver_slot: slot_b,
            } = exchange
                .transfer(
                    DomainRealm::new(dom_a, &mut caps_a),
                    DomainRealm::new(dom_b, &mut caps_b),
                    CapTransfer::Move(slot_a),
                )
                .unwrap()
            else {
                panic!("expected Delivered Move");
            };
            let TransferOutcome::Delivered {
                receiver_slot: frozen_slot_a,
            } = exchange
                .transfer(
                    DomainRealm::new(dom_b, &mut caps_b),
                    DomainRealm::new(dom_a, &mut caps_a),
                    CapTransfer::Freeze(slot_b),
                )
                .unwrap()
            else {
                panic!("expected Delivered Freeze");
            };
            (slot_b, frozen_slot_a)
        };

        {
            let mut dom_b_mmu = DomainCapMmu::new(dom_b, &caps_b, &mut mmu);
            assert_eq!(
                dom_b_mmu.map_page_slot(slot_b, vpage, PageAccess::ReadWrite),
                Err(CapFault::InsufficientRights)
            );
            dom_b_mmu
                .map_page_slot(slot_b, vpage, PageAccess::ReadOnly)
                .unwrap();
        }
        {
            let mut dom_a_mmu = DomainCapMmu::new(dom_a, &caps_a, &mut mmu);
            dom_a_mmu
                .map_page_slot(frozen_slot_a, vpage, PageAccess::ReadOnly)
                .unwrap();
            dom_a_mmu.unmap_page(vpage).unwrap();
        }
        DomainCapMmu::new(dom_b, &caps_b, &mut mmu)
            .unmap_page(vpage)
            .unwrap();

        let mut exchange = CapExchange::new(&mut space);
        assert!(matches!(
            exchange.revoke_and_release(DomainRealm::new(dom_b, &mut caps_b), slot_b),
            Ok(RevokeDisposition::PageReleased {
                disposition: FrameDisposition::Retained { .. },
                ..
            })
        ));
        assert_eq!(
            exchange.revoke_and_release(DomainRealm::new(dom_a, &mut caps_a), frozen_slot_a),
            Ok(RevokeDisposition::PageReleased {
                frame,
                disposition: FrameDisposition::ReclaimedFrozen,
            })
        );
        assert_eq!(pool.available(), 4);
    }

    #[test]
    fn domain_cap_portal_mediates_irq_eoi_timer_arming_and_clock_side_channels() {
        use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
        use crate::platform::FakePlatform;
        use crate::reaction::{ClockedReaction, IdleReaction};

        let caps_profile = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<2, 8>::new("aarch64", "EL1", caps_profile);
        let clock = ClockedReaction::with_clock(
            MonotonicClock::from_nanos(42_000_000),
            IdleReaction::new(),
        );

        let dom = DomainId::new(1);
        let mut table =
            SafeCapTable::new(SandboxProfile::MMIO_DRIVER, 8, 8, ArrayCapTable::<8>::new());
        let irq_slot = table
            .grant(Capability::Irq(IrqCap::new(IrqLine::new(33))))
            .unwrap();
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let timer_slot = table
            .grant(Capability::Timer(TimerCap::new(
                TimerRights::ArmAndRead,
                ten_ms,
            )))
            .unwrap();

        {
            let mut portal = DomainCapPortal::new(dom, &table, &mut platform);

            // Cannot forge TimerCap read using an IrqCap slot:
            assert_eq!(
                portal.read_uptime(irq_slot, &clock),
                Err(CapFault::WrongCapabilityKind)
            );
            assert_eq!(
                portal.read_uptime(timer_slot, &clock),
                Ok(MonotonicClock::from_nanos(42_000_000))
            );

            // Sub-floor 1 ms timer arm is blocked before reaching Platform:
            let one_ms = TimerQuantum::from_millis(1).unwrap();
            assert_eq!(
                portal.arm_timer_slot(timer_slot, one_ms),
                Err(CapFault::InsufficientRights)
            );

            // Authorized IRQ EOI and 20 ms timer arm emit verified KernelIntents:
            portal.acknowledge_irq_slot(irq_slot).unwrap();
            let twenty_ms = TimerQuantum::from_millis(20).unwrap();
            portal.arm_timer_slot(timer_slot, twenty_ms).unwrap();
        }

        assert_eq!(
            platform.recorded_intents(),
            &[
                KernelIntent::AcknowledgeIrq(IrqLine::new(33)),
                KernelIntent::ArmTimer(TimerQuantum::from_millis(20).unwrap()),
            ]
        );
    }
}
