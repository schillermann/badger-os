#![forbid(unsafe_code)]

use core::fmt;

/// Process-local `CapTable` slot index (`Handle(n)`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CapSlot(u16);

impl CapSlot {
    /// Primary code-free constructor wrapping a process-local capability slot index.
    #[must_use]
    pub const fn new(index: u16) -> Self {
        Self(index)
    }

    /// Returns the numeric slot index within the caller's `CapTable`.
    #[must_use]
    pub const fn index(self) -> u16 {
        self.0
    }
}

impl fmt::Display for CapSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "slot({})", self.0)
    }
}

/// Optional capability transfer mode accompanying the unified IPC syscall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapTransfer {
    /// Register-only IPC message with no capability slot transfer (`0`).
    None,
    /// Zero-copy exclusive ownership handoff (`1`, unmapped from sender).
    Move(CapSlot),
    /// Immutable read-only broadcast sharing (`2`, downgraded to `Frozen`).
    Freeze(CapSlot),
}

impl CapTransfer {
    /// Encodes the 2-bit transfer kind tag for register `x6[1:0]`.
    #[must_use]
    const fn kind_bits(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Move(_) => 1,
            Self::Freeze(_) => 2,
        }
    }

    /// Encodes the 16-bit transfer slot index for register `x7[15:0]`.
    #[must_use]
    const fn slot_bits(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Move(slot) | Self::Freeze(slot) => slot.index() as u64,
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

/// Operation selector encoded in `x6[15:8]` (`a6[15:8]` on RISC-V) of the unified IPC syscall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcVerb {
    /// Raw / bootstrap kernel probe or direct reply image (`0`).
    Raw,
    /// Synchronous blocking send onto `channel` with optional [`CapTransfer`] (`1`).
    Send,
    /// Synchronous blocking receive from `channel` (`2`).
    Receive,
    /// Atomic synchronous two-way RPC (`Send` + suspend awaiting `Reply`) (`3`).
    Call,
    /// Non-blocking send returning [`IpcStatus::WouldBlock`] if no receiver is waiting (`4`).
    TrySend,
    /// Non-blocking receive returning [`IpcStatus::WouldBlock`] if no message is waiting (`5`).
    TryReceive,
    /// Synchronous server reply waking the earliest pending [`Self::Call`] caller (`6`).
    Reply,
    /// Maps a 4 KiB peripheral register frame from caller's `MmioCap` (`7`).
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
    /// Unrecognized ABI verb byte.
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

/// Outcome status encoded in `x6[23:16]` (`a6[23:16]` on RISC-V) when the kernel imbues a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcStatus {
    /// Message (and optional [`CapTransfer`] into receiver slot) delivered cleanly (`0`).
    Delivered,
    /// Non-blocking `TrySend` / `TryReceive` had no ready rendezvous partner (`1`).
    WouldBlock,
    /// Specified `channel` or `CapTransfer` slot failed `CapTable` authorization (`2`).
    InvalidCapability,
    /// Target endpoint is closed, revoked, or partner exited (`3`).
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

/// Exact 8-register (`x0..x7` / `a0..a7`) wire image of Badger OS's unified IPC syscall.
///
/// Layout:
/// - `words[0..6]` (`x0..x5`): 48-byte fixed register payload.
/// - `control` (`x6`): `[1:0]` transfer kind, `[15:8]` [`IpcVerb`], `[23:16]` [`IpcStatus`].
/// - `slots` (`x7`): `[15:0]` transfer [`CapSlot`], `[31:16]` channel [`CapSlot`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireFrame {
    words: [u64; 6],
    control: u64,
    slots: u64,
}

impl WireFrame {
    /// Primary code-free constructor binding raw register values (`x0..x5`, `x6`, `x7`).
    #[must_use]
    pub const fn from_raw(words: [u64; 6], control: u64, slots: u64) -> Self {
        Self {
            words,
            control,
            slots,
        }
    }

    /// Secondary constructor packing an outbound unified IPC request into `x0..x7`.
    #[must_use]
    pub const fn request(
        verb: IpcVerb,
        channel: CapSlot,
        words: [u64; 6],
        transfer: CapTransfer,
    ) -> Self {
        let control = transfer.kind_bits() | ((verb.to_abi_byte() as u64) << 8);
        let slots = transfer.slot_bits() | ((channel.index() as u64) << 16);
        Self::from_raw(words, control, slots)
    }

    /// Secondary constructor packing a successful `EL1 -> EL0` delivery image.
    #[must_use]
    pub const fn delivery(words: [u64; 6], delivered: CapTransfer) -> Self {
        let control = delivered.kind_bits() | ((IpcStatus::Delivered.to_abi_byte() as u64) << 16);
        let slots = delivered.slot_bits();
        Self::from_raw(words, control, slots)
    }

    /// Secondary constructor packing a scrubbed status-only reply (`words = [0; 6]`).
    #[must_use]
    pub const fn status_only(status: IpcStatus) -> Self {
        let control = (status.to_abi_byte() as u64) << 16;
        Self::from_raw([0; 6], control, 0)
    }

    /// Returns the 6 fixed register payload words (`x0..x5`).
    #[must_use]
    pub const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    /// Returns the packed control register (`x6` / `a6`).
    #[must_use]
    pub const fn control_reg(self) -> u64 {
        self.control
    }

    /// Returns the packed capability-slot register (`x7` / `a7`).
    #[must_use]
    pub const fn slots_reg(self) -> u64 {
        self.slots
    }

    /// Decodes the [`IpcVerb`] from `x6[15:8]`.
    #[must_use]
    pub const fn verb(self) -> IpcVerb {
        IpcVerb::from_abi_byte(((self.control >> 8) & 0xff) as u8)
    }

    /// Decodes the [`IpcStatus`] from `x6[23:16]`.
    #[must_use]
    pub const fn status(self) -> IpcStatus {
        IpcStatus::from_abi_byte(((self.control >> 16) & 0xff) as u8)
    }

    /// Decodes the target channel [`CapSlot`] from `x7[31:16]`.
    #[must_use]
    pub const fn channel(self) -> CapSlot {
        CapSlot::new(((self.slots >> 16) & 0xffff) as u16)
    }

    /// Decodes the optional [`CapTransfer`] from `x6[1:0]` and `x7[15:0]`.
    #[must_use]
    pub const fn transfer(self) -> CapTransfer {
        let slot = CapSlot::new((self.slots & 0xffff) as u16);
        match self.control & 0x3 {
            1 => CapTransfer::Move(slot),
            2 => CapTransfer::Freeze(slot),
            _ => CapTransfer::None,
        }
    }
}

impl fmt::Display for WireFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "wire(verb={}, status={}, ch={}, xfer={})",
            self.verb(),
            self.status(),
            self.channel(),
            self.transfer()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_frame_packs_and_unpacks_all_verbs_statuses_and_transfers_losslessly() {
        let words = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let req = WireFrame::request(
            IpcVerb::Call,
            CapSlot::new(7),
            words,
            CapTransfer::Move(CapSlot::new(19)),
        );
        assert_eq!(req.words(), &words);
        assert_eq!(req.verb(), IpcVerb::Call);
        assert_eq!(req.status(), IpcStatus::Delivered);
        assert_eq!(req.channel(), CapSlot::new(7));
        assert_eq!(req.transfer(), CapTransfer::Move(CapSlot::new(19)));
        assert_eq!(req.control_reg(), 1 | (3 << 8));
        assert_eq!(req.slots_reg(), 19 | (7 << 16));

        let delivered = WireFrame::delivery(words, CapTransfer::Freeze(CapSlot::new(42)));
        assert_eq!(delivered.status(), IpcStatus::Delivered);
        assert_eq!(delivered.transfer(), CapTransfer::Freeze(CapSlot::new(42)));

        let err = WireFrame::status_only(IpcStatus::EndpointClosed);
        assert_eq!(err.words(), &[0; 6]);
        assert_eq!(err.status(), IpcStatus::EndpointClosed);
        assert_eq!(err.transfer(), CapTransfer::None);
    }

    #[test]
    fn verb_and_status_abi_bytes_match_kernel_specification() {
        for raw in [0_u8, 1, 2, 3, 4, 5, 6, 0xab] {
            assert_eq!(IpcVerb::from_abi_byte(raw).to_abi_byte(), raw);
        }
        for (raw, expected) in [
            (0_u8, IpcStatus::Delivered),
            (1, IpcStatus::WouldBlock),
            (2, IpcStatus::InvalidCapability),
            (3, IpcStatus::EndpointClosed),
            (4, IpcStatus::TransferRejected),
            (5, IpcStatus::InvalidVerb),
            (99, IpcStatus::InvalidVerb),
        ] {
            assert_eq!(IpcStatus::from_abi_byte(raw), expected);
        }
    }
}
