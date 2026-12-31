#![forbid(unsafe_code)]

use core::fmt;

use crate::gate::SyscallGate;
use crate::handle::{ChannelHandle, ExclusivePage, FrozenPage};
use crate::wire::{CapSlot, CapTransfer, IpcStatus, IpcVerb, WireFrame};

/// Typed IPC failure decoded from a non-`Delivered` [`IpcStatus`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcError {
    /// Non-blocking `TrySend` or `TryReceive` had no ready rendezvous partner.
    WouldBlock,
    /// Target `ChannelCap` or attached capability slot failed kernel authorization.
    InvalidCapability,
    /// Target endpoint was closed, revoked via `RevocationEpoch`, or its peer exited.
    EndpointClosed,
    /// Receiver's `CapTable` or `RamQuota` rejected the attached [`CapTransfer`].
    TransferRejected,
    /// Unrecognized [`IpcVerb`] or illegal protocol transition (e.g., `Reply` without caller).
    InvalidVerb,
}

impl IpcError {
    /// Converts an [`IpcStatus`] into `Ok(())` on `Delivered` or the matching [`IpcError`].
    pub const fn check_status(status: IpcStatus) -> Result<(), Self> {
        match status {
            IpcStatus::Delivered => Ok(()),
            IpcStatus::WouldBlock => Err(Self::WouldBlock),
            IpcStatus::InvalidCapability => Err(Self::InvalidCapability),
            IpcStatus::EndpointClosed => Err(Self::EndpointClosed),
            IpcStatus::TransferRejected => Err(Self::TransferRejected),
            IpcStatus::InvalidVerb => Err(Self::InvalidVerb),
        }
    }
}

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WouldBlock => f.write_str("ipc would block"),
            Self::InvalidCapability => f.write_str("invalid capability slot or rights"),
            Self::EndpointClosed => f.write_str("ipc endpoint closed or revoked"),
            Self::TransferRejected => f.write_str("capability transfer rejected by peer"),
            Self::InvalidVerb => f.write_str("invalid ipc verb or protocol state"),
        }
    }
}

/// Cohesive error returned when a linear [`ExclusivePage`] transfer fails, returning the
/// unconsumed [`ExclusivePage`] ownership back to the caller without anonymous tuples.
#[derive(Debug, PartialEq, Eq)]
pub struct PageTransferFault {
    error: IpcError,
    page: ExclusivePage,
}

impl PageTransferFault {
    /// Primary code-free constructor pairing the [`IpcError`] and returned [`ExclusivePage`].
    #[must_use]
    pub const fn new(error: IpcError, page: ExclusivePage) -> Self {
        Self { error, page }
    }

    /// Returns the underlying [`IpcError`].
    #[must_use]
    pub const fn error(&self) -> IpcError {
        self.error
    }

    /// Reclaims the unconsumed [`ExclusivePage`] handle.
    #[must_use]
    pub const fn into_page(self) -> ExclusivePage {
        self.page
    }
}

impl fmt::Display for PageTransferFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "page transfer failed ({}): {}", self.page, self.error)
    }
}

/// Immutable unified IPC message carrying 6 register words (`48` bytes) and an optional [`CapTransfer`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcMessage {
    words: [u64; 6],
    transfer: CapTransfer,
}

impl IpcMessage {
    /// Primary code-free constructor binding `words` and `transfer`.
    #[must_use]
    pub const fn new(words: [u64; 6], transfer: CapTransfer) -> Self {
        Self { words, transfer }
    }

    /// Secondary constructor for a register-only 6-word message with no capability transfer.
    #[must_use]
    pub const fn words_only(words: [u64; 6]) -> Self {
        Self::new(words, CapTransfer::None)
    }

    /// Secondary constructor for a zeroed register-only message.
    #[must_use]
    pub const fn empty() -> Self {
        Self::words_only([0; 6])
    }

    /// Secondary constructor attaching a `CapTransfer::Move(slot)` directive.
    #[must_use]
    pub const fn moving(words: [u64; 6], slot: CapSlot) -> Self {
        Self::new(words, CapTransfer::Move(slot))
    }

    /// Secondary constructor attaching a `CapTransfer::Freeze(slot)` directive.
    #[must_use]
    pub const fn freezing(words: [u64; 6], slot: CapSlot) -> Self {
        Self::new(words, CapTransfer::Freeze(slot))
    }

    /// Secondary constructor decoding a kernel reply [`WireFrame`], failing fast on non-`Delivered`.
    pub const fn from_wire(frame: WireFrame) -> Result<Self, IpcError> {
        match frame.status() {
            IpcStatus::Delivered => Ok(Self::new(*frame.words(), frame.transfer())),
            IpcStatus::WouldBlock => Err(IpcError::WouldBlock),
            IpcStatus::InvalidCapability => Err(IpcError::InvalidCapability),
            IpcStatus::EndpointClosed => Err(IpcError::EndpointClosed),
            IpcStatus::TransferRejected => Err(IpcError::TransferRejected),
            IpcStatus::InvalidVerb => Err(IpcError::InvalidVerb),
        }
    }

    /// Returns all 6 fixed register words (`48` bytes).
    #[must_use]
    pub const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    /// Returns the attached or delivered [`CapTransfer`].
    #[must_use]
    pub const fn transfer(self) -> CapTransfer {
        self.transfer
    }

    /// Interprets a delivered `CapTransfer::Move(slot)` as an owned [`ExclusivePage`] handle.
    #[must_use]
    pub const fn moved_page(self) -> Option<ExclusivePage> {
        match self.transfer {
            CapTransfer::Move(slot) => Some(ExclusivePage::new(slot)),
            CapTransfer::None | CapTransfer::Freeze(_) => None,
        }
    }

    /// Interprets a delivered `CapTransfer::Freeze(slot)` as a shared [`FrozenPage`] handle.
    #[must_use]
    pub const fn frozen_page(self) -> Option<FrozenPage> {
        match self.transfer {
            CapTransfer::Freeze(slot) => Some(FrozenPage::new(slot)),
            CapTransfer::None | CapTransfer::Move(_) => None,
        }
    }
}

impl fmt::Display for IpcMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "msg(w0={:#x}, w1={:#x}, xfer={})",
            self.words[0], self.words[1], self.transfer
        )
    }
}

/// Safe user-space IPC channel binding a [`ChannelHandle`] to a [`SyscallGate`].
pub struct Channel<G> {
    handle: ChannelHandle,
    gate: G,
}

impl<G> Channel<G> {
    /// Primary code-free constructor binding `handle` and syscall `gate`.
    #[must_use]
    pub const fn new(handle: ChannelHandle, gate: G) -> Self {
        Self { handle, gate }
    }

    /// Returns the bound [`ChannelHandle`].
    #[must_use]
    pub const fn handle(&self) -> ChannelHandle {
        self.handle
    }
}

impl<G: SyscallGate> Channel<G> {
    fn submit(&mut self, verb: IpcVerb, msg: IpcMessage) -> Result<IpcMessage, IpcError> {
        let outbound = WireFrame::request(verb, self.handle.slot(), *msg.words(), msg.transfer());
        IpcMessage::from_wire(self.gate.invoke(outbound))
    }

    /// Synchronous blocking send of `msg` on this channel.
    pub fn send(&mut self, msg: IpcMessage) -> Result<(), IpcError> {
        self.submit(IpcVerb::Send, msg).map(|_| ())
    }

    /// Non-blocking send returning [`IpcError::WouldBlock`] if no receiver is waiting.
    pub fn try_send(&mut self, msg: IpcMessage) -> Result<(), IpcError> {
        self.submit(IpcVerb::TrySend, msg).map(|_| ())
    }

    /// Synchronous blocking receive from this channel.
    pub fn receive(&mut self) -> Result<IpcMessage, IpcError> {
        self.submit(IpcVerb::Receive, IpcMessage::empty())
    }

    /// Non-blocking receive returning [`IpcError::WouldBlock`] if no message is waiting.
    pub fn try_receive(&mut self) -> Result<IpcMessage, IpcError> {
        self.submit(IpcVerb::TryReceive, IpcMessage::empty())
    }

    /// Atomic synchronous two-way RPC (`Call`): sends `request` and suspends until `Reply`.
    pub fn call(&mut self, request: IpcMessage) -> Result<IpcMessage, IpcError> {
        self.submit(IpcVerb::Call, request)
    }

    /// Synchronous server reply waking the earliest pending `Call` invoker on this channel.
    pub fn reply(&mut self, response: IpcMessage) -> Result<(), IpcError> {
        self.submit(IpcVerb::Reply, response).map(|_| ())
    }
}

/// Linear page-ownership IPC courier over a [`Channel`], enforcing Badger OS's
/// `1 Writer XOR N Readers` rule at compile time for `ExclusivePage` moves and freezes.
pub struct PageCourier<G> {
    channel: Channel<G>,
}

impl<G> PageCourier<G> {
    /// Primary code-free constructor wrapping an existing [`Channel`].
    #[must_use]
    pub const fn new(channel: Channel<G>) -> Self {
        Self { channel }
    }

    /// Secondary code-free constructor binding `handle` and `gate` directly.
    #[must_use]
    pub const fn open(handle: ChannelHandle, gate: G) -> Self {
        Self::new(Channel::new(handle, gate))
    }
}

impl<G: SyscallGate> PageCourier<G> {
    /// Zero-copy exclusive page handoff (`Move`) consuming `page` on success and returning it on error.
    pub fn send_exclusive(
        &mut self,
        words: [u64; 6],
        page: ExclusivePage,
    ) -> Result<(), PageTransferFault> {
        match self.channel.send(IpcMessage::moving(words, page.slot())) {
            Ok(()) => Ok(()),
            Err(err) => Err(PageTransferFault::new(err, page)),
        }
    }

    /// Immutable read-only page broadcast (`Freeze`) downgrading `page` into a [`FrozenPage`] on success.
    pub fn freeze_and_send(
        &mut self,
        words: [u64; 6],
        page: ExclusivePage,
    ) -> Result<FrozenPage, PageTransferFault> {
        match self.channel.send(IpcMessage::freezing(words, page.slot())) {
            Ok(()) => Ok(page.into_frozen()),
            Err(err) => Err(PageTransferFault::new(err, page)),
        }
    }

    /// Atomic two-way RPC (`Call`) moving `page` exclusively to the server; returns `page` on error.
    pub fn call_moving(
        &mut self,
        words: [u64; 6],
        page: ExclusivePage,
    ) -> Result<IpcMessage, PageTransferFault> {
        match self.channel.call(IpcMessage::moving(words, page.slot())) {
            Ok(reply) => Ok(reply),
            Err(err) => Err(PageTransferFault::new(err, page)),
        }
    }

    /// Synchronous server `Reply` moving `page` exclusively back to the waiting caller.
    pub fn reply_moving(
        &mut self,
        words: [u64; 6],
        page: ExclusivePage,
    ) -> Result<(), PageTransferFault> {
        match self.channel.reply(IpcMessage::moving(words, page.slot())) {
            Ok(()) => Ok(()),
            Err(err) => Err(PageTransferFault::new(err, page)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::FakeGate;

    #[test]
    fn channel_and_page_courier_execute_rpc_and_linear_page_transfers() {
        let mut fk = FakeGate::<6>::empty();
        // 1. call reply with moved page
        fk.enqueue(WireFrame::delivery(
            [100, 200, 0, 0, 0, 0],
            CapTransfer::Move(CapSlot::new(12)),
        ));
        // 2. send_exclusive succeeds
        fk.enqueue(WireFrame::status_only(IpcStatus::Delivered));
        // 3. freeze_and_send succeeds
        fk.enqueue(WireFrame::status_only(IpcStatus::Delivered));
        // 4. send_exclusive fails -> page reclaimed
        fk.enqueue(WireFrame::status_only(IpcStatus::TransferRejected));
        // 5. reply_moving succeeds
        fk.enqueue(WireFrame::status_only(IpcStatus::Delivered));

        let mut ch = Channel::new(ChannelHandle::from_index(3), &mut fk);
        let reply = ch.call(IpcMessage::words_only([1, 2, 3, 4, 5, 6])).unwrap();
        assert_eq!(reply.words(), &[100, 200, 0, 0, 0, 0]);
        assert_eq!(reply.moved_page().unwrap().slot(), CapSlot::new(12));

        let mut courier = PageCourier::new(ch);
        courier
            .send_exclusive([0xaa, 0, 0, 0, 0, 0], ExclusivePage::from_index(5))
            .unwrap();

        let frozen_b = courier
            .freeze_and_send([0xbb, 0, 0, 0, 0, 0], ExclusivePage::from_index(6))
            .unwrap();
        assert_eq!(frozen_b.slot(), CapSlot::new(6));

        let fault = courier
            .send_exclusive([0xcc, 0, 0, 0, 0, 0], ExclusivePage::from_index(7))
            .unwrap_err();
        assert_eq!(fault.error(), IpcError::TransferRejected);
        let reclaimed = fault.into_page();
        assert_eq!(reclaimed.slot(), CapSlot::new(7));

        courier
            .reply_moving([0xdd, 0, 0, 0, 0, 0], reclaimed)
            .unwrap();

        assert_eq!(fk.recorded_count(), 5);
        assert_eq!(fk.recorded(0).unwrap().verb(), IpcVerb::Call);
        assert_eq!(fk.recorded(0).unwrap().channel(), CapSlot::new(3));
        assert_eq!(
            fk.recorded(1).unwrap().transfer(),
            CapTransfer::Move(CapSlot::new(5))
        );
        assert_eq!(
            fk.recorded(2).unwrap().transfer(),
            CapTransfer::Freeze(CapSlot::new(6))
        );
        assert_eq!(fk.recorded(4).unwrap().verb(), IpcVerb::Reply);
        assert_eq!(
            fk.recorded(4).unwrap().transfer(),
            CapTransfer::Move(CapSlot::new(7))
        );
    }

    #[test]
    fn channel_maps_all_ipc_error_statuses_accurately() {
        let mut fk = FakeGate::<5>::empty();
        fk.enqueue(WireFrame::status_only(IpcStatus::WouldBlock));
        fk.enqueue(WireFrame::status_only(IpcStatus::InvalidCapability));
        fk.enqueue(WireFrame::status_only(IpcStatus::EndpointClosed));
        fk.enqueue(WireFrame::status_only(IpcStatus::TransferRejected));
        fk.enqueue(WireFrame::status_only(IpcStatus::InvalidVerb));

        let mut ch = Channel::new(ChannelHandle::from_index(1), fk);
        assert_eq!(ch.try_receive().unwrap_err(), IpcError::WouldBlock);
        assert_eq!(
            ch.try_send(IpcMessage::empty()).unwrap_err(),
            IpcError::InvalidCapability
        );
        assert_eq!(ch.receive().unwrap_err(), IpcError::EndpointClosed);
        assert_eq!(
            ch.reply(IpcMessage::empty()).unwrap_err(),
            IpcError::TransferRejected
        );
        assert_eq!(
            ch.send(IpcMessage::empty()).unwrap_err(),
            IpcError::InvalidVerb
        );
    }
}
