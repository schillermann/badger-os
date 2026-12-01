use core::fmt;

/// 4 KiB architectural base page size (`4096` bytes) shared across supported ISAs.
pub(crate) const PAGE_SIZE: u64 = 4096;
const PAGE_OFFSET_MASK: u64 = PAGE_SIZE - 1;

/// Unforgeable protection-domain identifier (kernel domain `0` or isolated user process).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DomainId(u16);

impl DomainId {
    /// Privileged kernel protection domain (`DomainId(0)`).
    pub const KERNEL: Self = Self(0);

    /// Wraps a raw 16-bit domain identifier.
    pub const fn new(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the numeric identifier for hardware table indexing.
    pub const fn raw(self) -> u16 {
        self.0
    }
}

/// 4 KiB-aligned physical memory frame address.
///
/// Unaligned physical frame addresses cannot be constructed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FrameAddress(u64);

impl FrameAddress {
    /// Architectural 4 KiB physical frame size in bytes.
    pub const SIZE: u64 = 4096;

    /// Constructs a `FrameAddress` from a 4 KiB frame index (`index * 4096`).
    pub const fn from_frame_index(index: u64) -> Self {
        Self(index << 12)
    }

    /// Constructs a `FrameAddress` if and only if `raw_paddr` is 4 KiB-aligned.
    #[must_use]
    pub const fn from_aligned(raw_paddr: u64) -> Option<Self> {
        if raw_paddr & PAGE_OFFSET_MASK == 0 {
            Some(Self(raw_paddr))
        } else {
            None
        }
    }

    /// Returns the guaranteed 4 KiB-aligned physical base address.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// 4 KiB-aligned virtual page base address within a protection domain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VirtualPage(u64);

impl VirtualPage {
    /// Null guard virtual page (`0x0000_0000`) forbidden from user or kernel mapping.
    pub const NULL: Self = Self(0);

    /// Constructs a `VirtualPage` from a 4 KiB virtual page number (`vpn * 4096`).
    pub const fn from_page_number(vpn: u64) -> Self {
        Self(vpn << 12)
    }

    /// Constructs a `VirtualPage` if and only if `raw_vaddr` is 4 KiB-aligned.
    #[must_use]
    pub const fn from_aligned(raw_vaddr: u64) -> Option<Self> {
        if raw_vaddr & PAGE_OFFSET_MASK == 0 {
            Some(Self(raw_vaddr))
        } else {
            None
        }
    }

    /// Returns `true` when this page points at the unmappable `0x0` guard page.
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    /// Returns the guaranteed 4 KiB-aligned virtual base address.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Hardware MMU page access permissions enforcing compile-time `W^X`.
///
/// Notice that no writable-and-executable (`RWX`) variant exists: violating `W^X`
/// is unrepresentable in the type system.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageAccess {
    /// Read-only data (`R--`), valid for `Frozen` (`&Page`) or `Exclusive` pages.
    ReadOnly,
    /// Read/write data (`RW-`, non-executable), valid strictly for `Exclusive` (`&mut Page`).
    ReadWrite,
    /// Read/execute code (`R-X`, non-writable), enforcing strict `W^X`.
    ReadExecute,
    /// Non-cacheable peripheral register aperture (`RW-`, non-executable), gated by `MmioCap`.
    DeviceMmio,
}

impl PageAccess {
    /// Returns `true` if two simultaneous mappings of the same physical frame with `self`
    /// and `other` satisfy Badger OS's `1 Writer XOR N Readers` memory-ownership law.
    ///
    /// Only immutable [`Self::ReadOnly`] and [`Self::ReadExecute`] mappings may coexist;
    /// [`Self::ReadWrite`] and [`Self::DeviceMmio`] require strict exclusivity.
    #[must_use]
    pub const fn coexists_with(self, other: Self) -> bool {
        matches!(
            (self, other),
            (
                Self::ReadOnly | Self::ReadExecute,
                Self::ReadOnly | Self::ReadExecute
            )
        )
    }
}

impl fmt::Display for PageAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly => f.write_str("R--"),
            Self::ReadWrite => f.write_str("RW-"),
            Self::ReadExecute => f.write_str("R-X"),
            Self::DeviceMmio => f.write_str("MMIO"),
        }
    }
}

/// Monotonic kernel uptime clock accumulated strictly from hardware timer ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonotonicClock {
    nanos: u64,
}

impl MonotonicClock {
    /// Zeroed initial clock reading (`0` ns).
    pub const ZERO: Self = Self { nanos: 0 };

    /// Primary code-free constructor wrapping an elapsed nanosecond reading.
    pub const fn from_nanos(nanos: u64) -> Self {
        Self { nanos }
    }

    /// Secondary constructor starting at `0` nanoseconds.
    pub const fn new() -> Self {
        Self::from_nanos(0)
    }

    /// Advances the clock monotonically by `delta_ns`, saturating at `u64::MAX`.
    pub fn advance(&mut self, delta_ns: u64) {
        self.nanos = self.nanos.saturating_add(delta_ns);
    }

    /// Returns saturating nanoseconds elapsed between `earlier` and `self`.
    #[must_use]
    pub const fn elapsed_since(self, earlier: Self) -> u64 {
        self.nanos.saturating_sub(earlier.nanos)
    }

    /// Returns `true` once `self` has reached or passed `deadline`.
    #[must_use]
    pub const fn has_reached(self, deadline: Self) -> bool {
        self.nanos >= deadline.nanos
    }

    /// Returns elapsed nanoseconds since boot.
    #[must_use]
    pub const fn nanos(self) -> u64 {
        self.nanos
    }
}

impl fmt::Display for MonotonicClock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}ns", self.nanos)
    }
}

/// Hardware interrupt line identifier (for example an ARM GIC INTID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IrqLine(u32);

impl IrqLine {
    /// Wraps a hardware interrupt line number.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the numeric interrupt line identifier.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Process-local `CapTable` slot index (`Handle(n)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapSlot(u16);

impl CapSlot {
    /// Wraps a local capability slot index.
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// Returns the slot index within the caller's `CapTable`.
    pub const fn index(self) -> u16 {
        self.0
    }
}

/// Optional capability transfer mode accompanying the single unified IPC syscall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapTransfer {
    /// Register-only IPC message with no capability slot transfer.
    None,
    /// Zero-copy exclusive ownership handoff (`Option::take` from sender to receiver).
    Move(CapSlot),
    /// Immutable read-only broadcast sharing (`Frozen` state).
    Freeze(CapSlot),
}

impl CapTransfer {
    /// Projects this transfer mode onto `target_slot` (such as the newly granted slot in a receiver's `CapTable`).
    #[must_use]
    pub const fn rebound(self, target_slot: CapSlot) -> Self {
        match self {
            Self::None => Self::None,
            Self::Move(_) => Self::Move(target_slot),
            Self::Freeze(_) => Self::Freeze(target_slot),
        }
    }
}

impl fmt::Display for CapTransfer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("none"),
            Self::Move(slot) => write!(f, "move(slot={})", slot.index()),
            Self::Freeze(slot) => write!(f, "freeze(slot={})", slot.index()),
        }
    }
}

/// Operation selector encoded in `x6[15:8]` (`a6[15:8]` on RISC-V) of the single unified IPC syscall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcVerb {
    /// Raw / bootstrap kernel probe or direct reply image (`0`).
    Raw,
    /// Synchronous blocking send onto `channel` with optional [`CapTransfer`] (`1`).
    Send,
    /// Synchronous blocking receive from `channel` (`2`).
    Receive,
    /// Atomic synchronous two-way RPC (`Send` + suspend awaiting `Reply` on `channel`) (`3`).
    Call,
    /// Non-blocking send returning [`IpcStatus::WouldBlock`] if no receiver is waiting (`4`).
    TrySend,
    /// Non-blocking receive returning [`IpcStatus::WouldBlock`] if no message is waiting (`5`).
    TryReceive,
    /// Synchronous server reply waking the earliest pending [`Self::Call`] origin on `channel` (`6`).
    Reply,
    /// Maps a 4 KiB peripheral register frame from caller's `MmioCap` into its `TTBR0` (`7`).
    MapMmio,
    /// Waits for a hardware interrupt bound to caller's `IrqCap` (`8`).
    IrqWait,
    /// Acknowledges and re-arms the hardware interrupt bound to caller's `IrqCap` (`9`).
    IrqAck,
    /// Submits a validated SoC DMA transfer using caller's `DmaCap` + `Exclusive` `PageCap` (`10`).
    DmaSubmit,
    /// Completes and unpins a finished SoC DMA transfer (`11`).
    DmaComplete,
    /// Maps an owned `Exclusive` `PageCap` into caller's hardware IOMMU/SMMU stream (`12`).
    IommuMap,
    /// Unmaps an IOVA from caller's hardware IOMMU/SMMU stream and flushes its IOTLB (`13`).
    IommuUnmap,
    /// Unrecognized ABI verb byte supplied by untrusted user registers.
    Unknown(u8),
}

impl IpcVerb {
    /// Encodes this verb into its 8-bit register representation.
    #[must_use]
    pub const fn to_abi_byte(self) -> u8 {
        match self {
            Self::Raw => 0,
            Self::Send => 1,
            Self::Receive => 2,
            Self::Call => 3,
            Self::TrySend => 4,
            Self::TryReceive => 5,
            Self::Reply => 6,
            Self::MapMmio => 7,
            Self::IrqWait => 8,
            Self::IrqAck => 9,
            Self::DmaSubmit => 10,
            Self::DmaComplete => 11,
            Self::IommuMap => 12,
            Self::IommuUnmap => 13,
            Self::Unknown(code) => code,
        }
    }

    /// Decodes an 8-bit register byte into an [`IpcVerb`] without panicking.
    #[must_use]
    pub const fn from_abi_byte(raw: u8) -> Self {
        match raw {
            0 => Self::Raw,
            1 => Self::Send,
            2 => Self::Receive,
            3 => Self::Call,
            4 => Self::TrySend,
            5 => Self::TryReceive,
            6 => Self::Reply,
            7 => Self::MapMmio,
            8 => Self::IrqWait,
            9 => Self::IrqAck,
            10 => Self::DmaSubmit,
            11 => Self::DmaComplete,
            12 => Self::IommuMap,
            13 => Self::IommuUnmap,
            other => Self::Unknown(other),
        }
    }
}

impl fmt::Display for IpcVerb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Raw => f.write_str("raw"),
            Self::Send => f.write_str("send"),
            Self::Receive => f.write_str("recv"),
            Self::Call => f.write_str("call"),
            Self::TrySend => f.write_str("try_send"),
            Self::TryReceive => f.write_str("try_recv"),
            Self::Reply => f.write_str("reply"),
            Self::MapMmio => f.write_str("map_mmio"),
            Self::IrqWait => f.write_str("irq_wait"),
            Self::IrqAck => f.write_str("irq_ack"),
            Self::DmaSubmit => f.write_str("dma_submit"),
            Self::DmaComplete => f.write_str("dma_complete"),
            Self::IommuMap => f.write_str("iommu_map"),
            Self::IommuUnmap => f.write_str("iommu_unmap"),
            Self::Unknown(code) => write!(f, "unknown({code:#x})"),
        }
    }
}

/// Outcome status encoded in `x6[23:16]` (`a6[23:16]` on RISC-V) when the kernel imbues an IPC result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcStatus {
    /// Message (and optional [`CapTransfer`] into receiver slot) delivered cleanly (`0`).
    Delivered,
    /// Non-blocking `TrySend` / `TryReceive` had no ready rendezvous partner (`1`).
    WouldBlock,
    /// Specified `channel` or `CapTransfer` slot failed `CapTable` authorization (`2`).
    InvalidCapability,
    /// Target endpoint is closed, its [`crate::RevocationEpoch`] was bumped, or partner exited (`3`).
    EndpointClosed,
    /// Destination `CapTable` or `RamQuota` rejected the attached [`CapTransfer`] (`4`).
    TransferRejected,
    /// Unrecognized [`IpcVerb`] or illegal protocol operation (`5`).
    InvalidVerb,
}

impl IpcStatus {
    /// Encodes this status into its 8-bit register representation.
    #[must_use]
    pub const fn to_abi_byte(self) -> u8 {
        match self {
            Self::Delivered => 0,
            Self::WouldBlock => 1,
            Self::InvalidCapability => 2,
            Self::EndpointClosed => 3,
            Self::TransferRejected => 4,
            Self::InvalidVerb => 5,
        }
    }

    /// Decodes an 8-bit register byte into an [`IpcStatus`].
    #[must_use]
    pub const fn from_abi_byte(raw: u8) -> Self {
        match raw {
            0 => Self::Delivered,
            1 => Self::WouldBlock,
            2 => Self::InvalidCapability,
            3 => Self::EndpointClosed,
            4 => Self::TransferRejected,
            _ => Self::InvalidVerb,
        }
    }
}

impl fmt::Display for IpcStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Delivered => f.write_str("delivered"),
            Self::WouldBlock => f.write_str("would_block"),
            Self::InvalidCapability => f.write_str("invalid_cap"),
            Self::EndpointClosed => f.write_str("endpoint_closed"),
            Self::TransferRejected => f.write_str("transfer_rejected"),
            Self::InvalidVerb => f.write_str("invalid_verb"),
        }
    }
}

/// Cohesive IPC control descriptor carried in `x6..x7` (`a6..a7` on RISC-V) alongside the 6 payload words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcControl {
    verb: IpcVerb,
    status: IpcStatus,
    channel: CapSlot,
    transfer: CapTransfer,
}

impl IpcControl {
    /// Primary code-free constructor binding `verb`, `status`, `channel`, and `transfer`.
    #[must_use]
    pub const fn new(
        verb: IpcVerb,
        status: IpcStatus,
        channel: CapSlot,
        transfer: CapTransfer,
    ) -> Self {
        Self {
            verb,
            status,
            channel,
            transfer,
        }
    }

    /// Secondary constructor for raw / legacy payloads (`Raw`, `Delivered`, `slot 0`).
    #[must_use]
    pub const fn raw(transfer: CapTransfer) -> Self {
        Self::new(
            IpcVerb::Raw,
            IpcStatus::Delivered,
            CapSlot::new(0),
            transfer,
        )
    }

    /// Secondary constructor for an outbound `EL0 -> EL1` unified IPC request on `channel`.
    #[must_use]
    pub const fn request(verb: IpcVerb, channel: CapSlot, transfer: CapTransfer) -> Self {
        Self::new(verb, IpcStatus::Delivered, channel, transfer)
    }

    /// Secondary constructor for a successful `EL1 -> EL0` IPC delivery (`delivered` holds receiver's slot).
    #[must_use]
    pub const fn delivery(delivered: CapTransfer) -> Self {
        Self::new(
            IpcVerb::Raw,
            IpcStatus::Delivered,
            CapSlot::new(0),
            delivered,
        )
    }

    /// Secondary constructor for a failed `EL1 -> EL0` IPC syscall carrying `status`.
    #[must_use]
    pub const fn error(status: IpcStatus) -> Self {
        Self::new(IpcVerb::Raw, status, CapSlot::new(0), CapTransfer::None)
    }

    /// Returns the requested [`IpcVerb`].
    #[must_use]
    pub const fn verb(self) -> IpcVerb {
        self.verb
    }

    /// Returns the [`IpcStatus`] code.
    #[must_use]
    pub const fn status(self) -> IpcStatus {
        self.status
    }

    /// Returns the target `ChannelCap` [`CapSlot`] in the caller's `CapTable`.
    #[must_use]
    pub const fn channel(self) -> CapSlot {
        self.channel
    }

    /// Returns the optional [`CapTransfer`] directive (or delivered slot on reception).
    #[must_use]
    pub const fn transfer(self) -> CapTransfer {
        self.transfer
    }
}

/// Unified Badger OS IPC syscall payload: 6 register words (`48` bytes) + [`IpcControl`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyscallPayload {
    words: [u64; 6],
    control: IpcControl,
}

impl SyscallPayload {
    /// Primary code-free constructor binding `words` and `control`.
    #[must_use]
    pub const fn with_control(words: [u64; 6], control: IpcControl) -> Self {
        Self { words, control }
    }

    /// Secondary constructor preserving raw 6-word + [`CapTransfer`] construction.
    #[must_use]
    pub const fn new(words: [u64; 6], transfer: CapTransfer) -> Self {
        Self::with_control(words, IpcControl::raw(transfer))
    }

    /// Secondary constructor building a unified IPC request (`Send`, `Receive`, `Call`, `Reply`, etc.).
    #[must_use]
    pub const fn ipc_request(
        verb: IpcVerb,
        channel: CapSlot,
        words: [u64; 6],
        transfer: CapTransfer,
    ) -> Self {
        Self::with_control(words, IpcControl::request(verb, channel, transfer))
    }

    /// Secondary constructor building an `EL1 -> EL0` delivered IPC message image.
    #[must_use]
    pub const fn ipc_delivery(words: [u64; 6], delivered: CapTransfer) -> Self {
        Self::with_control(words, IpcControl::delivery(delivered))
    }

    /// Secondary constructor building an `EL1 -> EL0` IPC status error reply with scrubbed words.
    #[must_use]
    pub const fn ipc_error(status: IpcStatus) -> Self {
        Self::with_control([0; 6], IpcControl::error(status))
    }

    /// Returns the 6 fixed register words (`48` bytes).
    #[must_use]
    pub const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    /// Returns the requested or delivered capability slot transfer directive.
    #[must_use]
    pub const fn transfer(&self) -> CapTransfer {
        self.control.transfer()
    }

    /// Returns the full [`IpcControl`] header (`verb`, `status`, `channel`, and `transfer`).
    #[must_use]
    pub const fn control(&self) -> IpcControl {
        self.control
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_frame_and_page_addresses_reject_misaligned_inputs() {
        assert_eq!(
            FrameAddress::from_aligned(0x4008_0000).unwrap().raw(),
            0x4008_0000
        );
        assert!(FrameAddress::from_aligned(0x4008_0001).is_none());

        assert_eq!(
            VirtualPage::from_aligned(0x0001_0000).unwrap().raw(),
            0x0001_0000
        );
        assert!(VirtualPage::from_aligned(0x0001_0fff).is_none());
        assert!(VirtualPage::NULL.is_null());
        assert!(!VirtualPage::from_page_number(1).is_null());
    }

    #[test]
    fn page_access_coexistence_enforces_one_writer_xor_n_readers() {
        assert!(PageAccess::ReadOnly.coexists_with(PageAccess::ReadOnly));
        assert!(PageAccess::ReadOnly.coexists_with(PageAccess::ReadExecute));
        assert!(PageAccess::ReadExecute.coexists_with(PageAccess::ReadExecute));

        assert!(!PageAccess::ReadWrite.coexists_with(PageAccess::ReadWrite));
        assert!(!PageAccess::ReadWrite.coexists_with(PageAccess::ReadOnly));
        assert!(!PageAccess::ReadOnly.coexists_with(PageAccess::ReadWrite));
        assert!(!PageAccess::DeviceMmio.coexists_with(PageAccess::ReadOnly));
        assert!(!PageAccess::DeviceMmio.coexists_with(PageAccess::DeviceMmio));
    }

    #[test]
    fn monotonic_clock_advances_compares_deadlines_and_saturates_cleanly() {
        let mut clock = MonotonicClock::new();
        assert_eq!(clock, MonotonicClock::ZERO);
        clock.advance(400);
        let checkpoint = clock;
        clock.advance(600);
        assert_eq!(clock.nanos(), 1_000);
        assert_eq!(clock.elapsed_since(checkpoint), 600);
        assert!(clock.has_reached(MonotonicClock::from_nanos(1_000)));
        assert!(!clock.has_reached(MonotonicClock::from_nanos(1_001)));

        let mut near_max = MonotonicClock::from_nanos(u64::MAX - 5);
        near_max.advance(20);
        assert_eq!(near_max.nanos(), u64::MAX);
    }

    #[test]
    fn unified_ipc_control_and_syscall_payload_preserve_abi_round_trips() {
        for raw in [0_u8, 1, 2, 3, 4, 5, 6, 0xfe] {
            let verb = IpcVerb::from_abi_byte(raw);
            assert_eq!(verb.to_abi_byte(), raw);
        }
        for status in [
            IpcStatus::Delivered,
            IpcStatus::WouldBlock,
            IpcStatus::InvalidCapability,
            IpcStatus::EndpointClosed,
            IpcStatus::TransferRejected,
            IpcStatus::InvalidVerb,
        ] {
            assert_eq!(IpcStatus::from_abi_byte(status.to_abi_byte()), status);
        }

        let req = SyscallPayload::ipc_request(
            IpcVerb::Call,
            CapSlot::new(4),
            [10, 20, 30, 40, 50, 60],
            CapTransfer::Move(CapSlot::new(9)),
        );
        assert_eq!(req.control().verb(), IpcVerb::Call);
        assert_eq!(req.control().channel(), CapSlot::new(4));
        assert_eq!(req.transfer(), CapTransfer::Move(CapSlot::new(9)));
        assert_eq!(req.control().status(), IpcStatus::Delivered);
    }
}
