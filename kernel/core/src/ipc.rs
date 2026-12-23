use core::fmt;

use crate::captable::{ChannelRights, EndpointId, EpochLookup, RevocationEpoch, TransferOutcome};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{CapTransfer, DomainId, IpcStatus, IpcVerb, MonotonicClock, SyscallPayload};
use crate::event::{EventTarget, KernelEvent, PageFaultRecord};
use crate::platform::Platform;
use crate::process::{
    AdvanceOutcome, ProcessBlueprint, ProcessCapOp, ProcessCapOutcome, ProcessFault,
    ProcessMemoryOp, ProcessMemoryOutcome, ProcessSpace, ProcessStep,
};
use crate::reaction::{Reaction, TimeSource};
use crate::schedule::{BlockReason, ExitReason, ScheduleDecision, TaskTransition};

/// Maximum displaced domains returned in a single endpoint revocation or domain purge batch.
pub const MAX_DISPLACED_DOMAINS: usize = 64;

/// Cohesive routing command submitted to [`EndpointBank::route`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointOrder {
    origin: DomainId,
    endpoint: EndpointId,
    epoch: RevocationEpoch,
    payload: SyscallPayload,
}

impl EndpointOrder {
    /// Primary code-free constructor binding `origin`, `endpoint`, `epoch`, and `payload`.
    #[must_use]
    pub const fn new(
        origin: DomainId,
        endpoint: EndpointId,
        epoch: RevocationEpoch,
        payload: SyscallPayload,
    ) -> Self {
        Self {
            origin,
            endpoint,
            epoch,
            payload,
        }
    }

    /// Returns the invoking protection domain.
    #[must_use]
    pub const fn origin(self) -> DomainId {
        self.origin
    }

    /// Returns the target IPC [`EndpointId`].
    #[must_use]
    pub const fn endpoint(self) -> EndpointId {
        self.endpoint
    }

    /// Returns the caller's capability [`RevocationEpoch`].
    #[must_use]
    pub const fn epoch(self) -> RevocationEpoch {
        self.epoch
    }

    /// Returns the unified 6-word + [`crate::IpcControl`] [`SyscallPayload`].
    #[must_use]
    pub const fn payload(self) -> SyscallPayload {
        self.payload
    }
}

impl fmt::Display for EndpointOrder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "order(dom={}, {}, epoch={}, verb={})",
            self.origin.raw(),
            self.endpoint,
            self.epoch.raw(),
            self.payload.control().verb()
        )
    }
}

/// Matched cross-domain IPC exchange produced upon synchronous rendezvous.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExchangePair {
    origin: DomainId,
    target: DomainId,
    words: [u64; 6],
    transfer: CapTransfer,
}

impl ExchangePair {
    /// Primary code-free constructor binding `origin`, `target`, `words`, and `transfer`.
    #[must_use]
    pub const fn new(
        origin: DomainId,
        target: DomainId,
        words: [u64; 6],
        transfer: CapTransfer,
    ) -> Self {
        Self {
            origin,
            target,
            words,
            transfer,
        }
    }

    /// Returns the transmitting [`DomainId`].
    #[must_use]
    pub const fn origin(self) -> DomainId {
        self.origin
    }

    /// Returns the receiving [`DomainId`].
    #[must_use]
    pub const fn target(self) -> DomainId {
        self.target
    }

    /// Returns the 6-word register message (`48` bytes).
    #[must_use]
    pub const fn words(&self) -> &[u64; 6] {
        &self.words
    }

    /// Returns the optional [`CapTransfer`] directive attached by `origin`.
    #[must_use]
    pub const fn transfer(self) -> CapTransfer {
        self.transfer
    }
}

/// Scheduling transition required for [`ExchangePair::origin`] once rendezvous completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginDisposition {
    /// Origin was the active `Running` task (`Send`, `TrySend`, or `Reply`) and stays runnable.
    ContinueRunning,
    /// Origin was parked in `Blocked(IpcSend)` for a one-way `Send` and must now wake.
    WakeBlockedOrigin,
    /// Origin was the active `Running` `Call` invoker and must now park in `Blocked(IpcReply)`.
    ParkForReply(EndpointId),
    /// Origin was already parked in `Blocked(IpcSend)` from an earlier `Call` and stays parked awaiting `Reply`.
    HoldParkedForReply,
}

/// Scheduling transition required for [`ExchangePair::target`] once rendezvous completes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetDisposition {
    /// Target was the active `Running` `Receive` / `TryReceive` task and stays runnable.
    ContinueRunning,
    /// Target was parked in `Blocked(IpcRecv)` or `Blocked(IpcReply)` and must now wake.
    WakeBlockedTarget,
}

/// Outcome directive returned by [`EndpointBank::route`] (*Tell, Don't Ask*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RendezvousDirective {
    /// Partner was ready; deliver `exchange` and enact `origin_step` + `target_step`.
    Deliver {
        exchange: ExchangePair,
        origin_step: OriginDisposition,
        target_step: TargetDisposition,
    },
    /// Partner was not yet ready; suspend the active caller with `BlockReason`.
    SuspendOrigin(BlockReason),
    /// Complete the non-blocking syscall inline by imbuing `SyscallPayload` (e.g. `WouldBlock`).
    CompleteInline(SyscallPayload),
}

/// Fixed-capacity `no_std` value object listing domains displaced when an endpoint is revoked or purged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplacedDomains {
    domains: [DomainId; MAX_DISPLACED_DOMAINS],
    len: usize,
}

impl DisplacedDomains {
    const fn from_parts(domains: [DomainId; MAX_DISPLACED_DOMAINS], len: usize) -> Self {
        Self { domains, len }
    }

    /// Secondary code-free constructor creating an empty displaced set.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([DomainId::KERNEL; MAX_DISPLACED_DOMAINS], 0)
    }

    fn push_unique(&mut self, domain: DomainId) {
        if domain == DomainId::KERNEL || self.domains[..self.len].contains(&domain) {
            return;
        }
        assert!(
            self.len < MAX_DISPLACED_DOMAINS,
            "DisplacedDomains batch capacity invariant violated"
        );
        self.domains[self.len] = domain;
        self.len += 1;
    }

    /// Returns the slice of displaced user [`DomainId`]s that must be woken with `EndpointClosed`.
    #[must_use]
    pub fn domains(&self) -> &[DomainId] {
        &self.domains[..self.len]
    }
}

impl Default for DisplacedDomains {
    fn default() -> Self {
        Self::new()
    }
}

/// Failure reason returned by [`EndpointBank`] and [`IpcPortal`] operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IpcFault {
    /// [`DomainId::KERNEL`] cannot invoke unprivileged `EL0` IPC endpoints.
    KernelOriginForbidden,
    /// Unrecognized [`IpcVerb`] or non-`None` [`CapTransfer`] attached to `Receive` / `TryReceive`.
    InvalidVerb,
    /// Target [`EndpointId`] exceeds configured ceiling or has never been opened.
    InvalidEndpoint,
    /// Endpoint is already open at [`EndpointBank::open_endpoint`].
    EndpointAlreadyOpen,
    /// Endpoint is closed and cannot accept messages.
    EndpointClosed,
    /// Caller's [`crate::ChannelCap`] carries a stale [`RevocationEpoch`].
    StaleEpoch,
    /// Endpoint table has no free slots remaining.
    EndpointTableFull,
    /// Per-endpoint FIFO wait ring has reached `WAIT_CAP`.
    WaitQueueFull,
    /// Endpoint bank has been locked against new `open_endpoint` calls by [`SealedEndpointBank`].
    BankSealed,
    /// `IpcVerb::Reply` invoked when no `Call` origin is awaiting a reply on the endpoint.
    NoPendingCall,
    /// Domain attempted to rendezvous with itself on the same endpoint.
    SelfRendezvous,
    /// Capability authorization, cross-domain transfer, or scheduling transition failed.
    Process(ProcessFault),
}

impl IpcFault {
    /// Maps this kernel-side IPC failure onto its ABI [`IpcStatus`] register projection.
    #[must_use]
    pub const fn to_status(self) -> IpcStatus {
        match self {
            Self::InvalidVerb | Self::NoPendingCall | Self::SelfRendezvous => {
                IpcStatus::InvalidVerb
            }
            Self::Process(_) => IpcStatus::InvalidCapability,
            Self::InvalidEndpoint
            | Self::EndpointClosed
            | Self::StaleEpoch
            | Self::EndpointTableFull
            | Self::WaitQueueFull
            | Self::BankSealed
            | Self::EndpointAlreadyOpen
            | Self::KernelOriginForbidden => IpcStatus::EndpointClosed,
        }
    }
}

impl IpcVerb {
    const fn required_rights(self) -> Result<ChannelRights, IpcFault> {
        match self {
            Self::Send | Self::TrySend | Self::Reply => Ok(ChannelRights::SendOnly),
            Self::Receive | Self::TryReceive => Ok(ChannelRights::ReceiveOnly),
            Self::Call => Ok(ChannelRights::Bidirectional),
            Self::Raw
            | Self::MapMmio
            | Self::IrqWait
            | Self::IrqAck
            | Self::DmaSubmit
            | Self::DmaComplete
            | Self::IommuMap
            | Self::IommuUnmap
            | Self::Unknown(_) => Err(IpcFault::InvalidVerb),
        }
    }
}

/// Getter-free 4-method hardware-blind IPC endpoint bank contract (`< 5` methods per *Elegant Objects* §3.1).
///
/// Named as a pure domain noun (`EndpointBank` without `-er` suffixes). Composes cleanly with
/// [`BoundedEndpointBank`], [`CappedEndpointBank`], [`EpochGuardedEndpointBank`],
/// [`SealedEndpointBank`], [`CountedEndpointBank`], [`TracedEndpointBank`], and the
/// [`SafeEndpointBank`] envelope.
pub trait EndpointBank {
    /// Opens (or re-opens after revocation) `id`, returning its active [`RevocationEpoch`].
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault>;

    /// Closes `id`, bumps its [`RevocationEpoch`], and drains all parked domains for wakeup.
    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault>;

    /// Routes `order` across `id`, matching a ready peer or parking the caller in FIFO order.
    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault>;

    /// Scrubs `domain` from all endpoint wait rings upon process exit or crash.
    fn purge_domain(&mut self, domain: DomainId);
}

impl<B: EndpointBank + ?Sized> EndpointBank for &mut B {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        (**self).open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        (**self).revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        (**self).route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        (**self).purge_domain(domain);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SendMode {
    OneWay,
    Call,
}

#[derive(Clone, Copy)]
struct PendingMessage {
    words: [u64; 6],
    transfer: CapTransfer,
}

impl PendingMessage {
    const EMPTY: Self = Self {
        words: [0; 6],
        transfer: CapTransfer::None,
    };
}

#[derive(Clone, Copy)]
struct OutboundParcel {
    domain: DomainId,
    mode: SendMode,
    message: PendingMessage,
}

impl OutboundParcel {
    const PLACEHOLDER: Self = Self {
        domain: DomainId::KERNEL,
        mode: SendMode::OneWay,
        message: PendingMessage::EMPTY,
    };
}

struct OutboundRing<const CAP: usize> {
    buf: [OutboundParcel; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> OutboundRing<CAP> {
    const fn new() -> Self {
        Self {
            buf: [OutboundParcel::PLACEHOLDER; CAP],
            head: 0,
            len: 0,
        }
    }

    const fn contains_domain(&self, domain: DomainId) -> bool {
        let mut offset = 0;
        while offset < self.len {
            let idx = (self.head + offset) % CAP;
            if self.buf[idx].domain.raw() == domain.raw() {
                return true;
            }
            offset += 1;
        }
        false
    }

    fn push_back(&mut self, parcel: OutboundParcel) -> Result<(), IpcFault> {
        if self.len >= CAP {
            return Err(IpcFault::WaitQueueFull);
        }
        let tail = (self.head + self.len) % CAP;
        self.buf[tail] = parcel;
        self.len += 1;
        Ok(())
    }

    fn pop_front(&mut self) -> Option<OutboundParcel> {
        if self.len == 0 {
            return None;
        }
        let front = self.buf[self.head];
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        Some(front)
    }

    fn drain_into(&mut self, out: &mut DisplacedDomains) {
        while let Some(parcel) = self.pop_front() {
            out.push_unique(parcel.domain);
        }
    }

    fn scrub_domain(&mut self, domain: DomainId) {
        let count = self.len;
        let start = self.head;
        let mut kept = [OutboundParcel::PLACEHOLDER; CAP];
        let mut write = 0;
        for offset in 0..count {
            let candidate = self.buf[(start + offset) % CAP];
            if candidate.domain != domain {
                kept[write] = candidate;
                write += 1;
            }
        }
        self.buf = kept;
        self.head = 0;
        self.len = write;
    }
}

struct DomainRing<const CAP: usize> {
    buf: [DomainId; CAP],
    head: usize,
    len: usize,
}

impl<const CAP: usize> DomainRing<CAP> {
    const fn new() -> Self {
        Self {
            buf: [DomainId::KERNEL; CAP],
            head: 0,
            len: 0,
        }
    }

    const fn contains(&self, domain: DomainId) -> bool {
        let mut offset = 0;
        while offset < self.len {
            let idx = (self.head + offset) % CAP;
            if self.buf[idx].raw() == domain.raw() {
                return true;
            }
            offset += 1;
        }
        false
    }

    fn push_back(&mut self, domain: DomainId) -> Result<(), IpcFault> {
        if self.len >= CAP {
            return Err(IpcFault::WaitQueueFull);
        }
        let tail = (self.head + self.len) % CAP;
        self.buf[tail] = domain;
        self.len += 1;
        Ok(())
    }

    fn pop_front(&mut self) -> Option<DomainId> {
        if self.len == 0 {
            return None;
        }
        let front = self.buf[self.head];
        self.head = (self.head + 1) % CAP;
        self.len -= 1;
        Some(front)
    }

    fn drain_into(&mut self, out: &mut DisplacedDomains) {
        while let Some(dom) = self.pop_front() {
            out.push_unique(dom);
        }
    }

    fn scrub_domain(&mut self, domain: DomainId) {
        let count = self.len;
        let start = self.head;
        let mut kept = [DomainId::KERNEL; CAP];
        let mut write = 0;
        for offset in 0..count {
            let candidate = self.buf[(start + offset) % CAP];
            if candidate != domain {
                kept[write] = candidate;
                write += 1;
            }
        }
        self.buf = kept;
        self.head = 0;
        self.len = write;
    }
}

struct EndpointQueues<const WAIT_CAP: usize> {
    outbound: OutboundRing<WAIT_CAP>,
    inbound: DomainRing<WAIT_CAP>,
    awaiting_reply: DomainRing<WAIT_CAP>,
}

impl<const WAIT_CAP: usize> EndpointQueues<WAIT_CAP> {
    const fn new() -> Self {
        Self {
            outbound: OutboundRing::new(),
            inbound: DomainRing::new(),
            awaiting_reply: DomainRing::new(),
        }
    }

    fn drain_all_into(&mut self, out: &mut DisplacedDomains) {
        self.outbound.drain_into(out);
        self.inbound.drain_into(out);
        self.awaiting_reply.drain_into(out);
    }

    fn scrub_domain(&mut self, domain: DomainId) {
        self.outbound.scrub_domain(domain);
        self.inbound.scrub_domain(domain);
        self.awaiting_reply.scrub_domain(domain);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiveMode {
    Blocking,
    NonBlocking,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EndpointLifecycle {
    Closed,
    Open,
}

struct EndpointSlot<const WAIT_CAP: usize> {
    id: EndpointId,
    epoch: RevocationEpoch,
    lifecycle: EndpointLifecycle,
    queues: EndpointQueues<WAIT_CAP>,
}

impl<const WAIT_CAP: usize> EndpointSlot<WAIT_CAP> {
    const fn placeholder() -> Self {
        Self {
            id: EndpointId::new(0),
            epoch: RevocationEpoch::INITIAL,
            lifecycle: EndpointLifecycle::Closed,
            queues: EndpointQueues::new(),
        }
    }

    fn route_outbound(
        &mut self,
        origin: DomainId,
        payload: SyscallPayload,
        mode: SendMode,
    ) -> Result<RendezvousDirective, IpcFault> {
        if self.queues.inbound.contains(origin) {
            return Err(IpcFault::SelfRendezvous);
        }
        if let Some(target) = self.queues.inbound.pop_front() {
            let origin_step = match mode {
                SendMode::OneWay => OriginDisposition::ContinueRunning,
                SendMode::Call => {
                    if let Err(err) = self.queues.awaiting_reply.push_back(origin) {
                        self.queues
                            .inbound
                            .push_back(target)
                            .expect("restoring popped inbound target within capacity");
                        return Err(err);
                    }
                    OriginDisposition::ParkForReply(self.id)
                }
            };
            return Ok(RendezvousDirective::Deliver {
                exchange: ExchangePair::new(origin, target, *payload.words(), payload.transfer()),
                origin_step,
                target_step: TargetDisposition::WakeBlockedTarget,
            });
        }

        self.queues.outbound.push_back(OutboundParcel {
            domain: origin,
            mode,
            message: PendingMessage {
                words: *payload.words(),
                transfer: payload.transfer(),
            },
        })?;
        Ok(RendezvousDirective::SuspendOrigin(BlockReason::IpcSend(
            self.id,
        )))
    }

    fn route_inbound(
        &mut self,
        target: DomainId,
        mode: ReceiveMode,
    ) -> Result<RendezvousDirective, IpcFault> {
        if self.queues.outbound.contains_domain(target) {
            return Err(IpcFault::SelfRendezvous);
        }
        if let Some(parcel) = self.queues.outbound.pop_front() {
            let origin_step = match parcel.mode {
                SendMode::OneWay => OriginDisposition::WakeBlockedOrigin,
                SendMode::Call => {
                    if let Err(err) = self.queues.awaiting_reply.push_back(parcel.domain) {
                        self.queues
                            .outbound
                            .push_back(parcel)
                            .expect("restoring popped outbound parcel within capacity");
                        return Err(err);
                    }
                    OriginDisposition::HoldParkedForReply
                }
            };
            return Ok(RendezvousDirective::Deliver {
                exchange: ExchangePair::new(
                    parcel.domain,
                    target,
                    parcel.message.words,
                    parcel.message.transfer,
                ),
                origin_step,
                target_step: TargetDisposition::ContinueRunning,
            });
        }

        match mode {
            ReceiveMode::Blocking => {
                self.queues.inbound.push_back(target)?;
                Ok(RendezvousDirective::SuspendOrigin(BlockReason::IpcRecv(
                    self.id,
                )))
            }
            ReceiveMode::NonBlocking => Ok(RendezvousDirective::CompleteInline(
                SyscallPayload::ipc_error(IpcStatus::WouldBlock),
            )),
        }
    }
}

/// Concrete synchronous FIFO rendezvous [`EndpointBank`] with built-in O(1) [`EpochLookup`]
/// session revocation (`docs/ARCHITECTURE.md` §3 & §5).
pub struct RendezvousEndpointBank<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize = 8> {
    slots: [EndpointSlot<WAIT_CAP>; MAX_ENDPOINTS],
    len: usize,
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize>
    RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    const fn from_parts(slots: [EndpointSlot<WAIT_CAP>; MAX_ENDPOINTS], len: usize) -> Self {
        Self { slots, len }
    }

    /// Secondary code-free constructor creating an empty rendezvous bank.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts([const { EndpointSlot::placeholder() }; MAX_ENDPOINTS], 0)
    }

    fn slot_index(&self, id: EndpointId) -> Option<usize> {
        self.slots[..self.len]
            .iter()
            .position(|entry| entry.id == id)
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> Default
    for RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> EpochLookup
    for RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn current_epoch(&self, endpoint: EndpointId) -> RevocationEpoch {
        self.slot_index(endpoint)
            .map_or(RevocationEpoch::INITIAL, |idx| self.slots[idx].epoch)
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> EndpointBank
    for RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        if let Some(idx) = self.slot_index(id) {
            if self.slots[idx].lifecycle == EndpointLifecycle::Open {
                return Err(IpcFault::EndpointAlreadyOpen);
            }
            self.slots[idx].lifecycle = EndpointLifecycle::Open;
            return Ok(self.slots[idx].epoch);
        }
        if self.len >= MAX_ENDPOINTS {
            return Err(IpcFault::EndpointTableFull);
        }
        self.slots[self.len] = EndpointSlot {
            id,
            epoch: RevocationEpoch::INITIAL,
            lifecycle: EndpointLifecycle::Open,
            queues: EndpointQueues::new(),
        };
        self.len += 1;
        Ok(RevocationEpoch::INITIAL)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        let idx = self.slot_index(id).ok_or(IpcFault::InvalidEndpoint)?;
        let slot = &mut self.slots[idx];
        slot.lifecycle = EndpointLifecycle::Closed;
        slot.epoch = slot.epoch.next();
        let mut displaced = DisplacedDomains::new();
        slot.queues.drain_all_into(&mut displaced);
        Ok(displaced)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        let origin = order.origin();
        if origin == DomainId::KERNEL {
            return Err(IpcFault::KernelOriginForbidden);
        }
        let idx = self
            .slot_index(order.endpoint())
            .ok_or(IpcFault::InvalidEndpoint)?;
        let slot = &mut self.slots[idx];
        if slot.lifecycle == EndpointLifecycle::Closed {
            return Err(IpcFault::EndpointClosed);
        }
        if order.epoch() != slot.epoch {
            return Err(IpcFault::StaleEpoch);
        }

        let payload = order.payload();
        let verb = payload.control().verb();
        match verb {
            IpcVerb::Send => slot.route_outbound(origin, payload, SendMode::OneWay),
            IpcVerb::Call => slot.route_outbound(origin, payload, SendMode::Call),
            IpcVerb::TrySend => {
                if slot.queues.inbound.contains(origin) {
                    return Err(IpcFault::SelfRendezvous);
                }
                if let Some(target) = slot.queues.inbound.pop_front() {
                    Ok(RendezvousDirective::Deliver {
                        exchange: ExchangePair::new(
                            origin,
                            target,
                            *payload.words(),
                            payload.transfer(),
                        ),
                        origin_step: OriginDisposition::ContinueRunning,
                        target_step: TargetDisposition::WakeBlockedTarget,
                    })
                } else {
                    Ok(RendezvousDirective::CompleteInline(
                        SyscallPayload::ipc_error(IpcStatus::WouldBlock),
                    ))
                }
            }
            IpcVerb::Receive => {
                if payload.transfer() != CapTransfer::None {
                    return Err(IpcFault::InvalidVerb);
                }
                slot.route_inbound(origin, ReceiveMode::Blocking)
            }
            IpcVerb::TryReceive => {
                if payload.transfer() != CapTransfer::None {
                    return Err(IpcFault::InvalidVerb);
                }
                slot.route_inbound(origin, ReceiveMode::NonBlocking)
            }
            IpcVerb::Reply => {
                let pending_origin = slot
                    .queues
                    .awaiting_reply
                    .pop_front()
                    .ok_or(IpcFault::NoPendingCall)?;
                if pending_origin == origin {
                    return Err(IpcFault::SelfRendezvous);
                }
                Ok(RendezvousDirective::Deliver {
                    exchange: ExchangePair::new(
                        origin,
                        pending_origin,
                        *payload.words(),
                        payload.transfer(),
                    ),
                    origin_step: OriginDisposition::ContinueRunning,
                    target_step: TargetDisposition::WakeBlockedTarget,
                })
            }
            IpcVerb::Raw
            | IpcVerb::MapMmio
            | IpcVerb::IrqWait
            | IpcVerb::IrqAck
            | IpcVerb::DmaSubmit
            | IpcVerb::DmaComplete
            | IpcVerb::IommuMap
            | IpcVerb::IommuUnmap
            | IpcVerb::Unknown(_) => Err(IpcFault::InvalidVerb),
        }
    }

    fn purge_domain(&mut self, domain: DomainId) {
        for idx in 0..self.len {
            self.slots[idx].queues.scrub_domain(domain);
        }
    }
}

/// [`EndpointBank`] decorator enforcing `endpoint.raw() < max_endpoints` and rejecting kernel callers.
pub struct BoundedEndpointBank<B> {
    max_endpoints: u32,
    origin: B,
}

impl<B> BoundedEndpointBank<B> {
    /// Code-free constructor capping admissible [`EndpointId`]s strictly below `max_endpoints`.
    #[must_use]
    pub const fn new(max_endpoints: u32, origin: B) -> Self {
        Self {
            max_endpoints,
            origin,
        }
    }

    const fn check_endpoint(&self, id: EndpointId) -> Result<(), IpcFault> {
        if id.raw() >= self.max_endpoints {
            Err(IpcFault::InvalidEndpoint)
        } else {
            Ok(())
        }
    }
}

impl<B: EndpointBank> EndpointBank for BoundedEndpointBank<B> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.check_endpoint(id)?;
        self.origin.open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        self.check_endpoint(id)?;
        self.origin.revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        if order.origin() == DomainId::KERNEL {
            return Err(IpcFault::KernelOriginForbidden);
        }
        self.check_endpoint(order.endpoint())?;
        self.origin.route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
    }
}

/// [`EndpointBank`] decorator enforcing a dynamic ceiling `max_open` on concurrently open endpoints.
pub struct CappedEndpointBank<B> {
    max_open: u16,
    open_count: u16,
    origin: B,
}

impl<B> CappedEndpointBank<B> {
    const fn with_count(max_open: u16, open_count: u16, origin: B) -> Self {
        Self {
            max_open,
            open_count,
            origin,
        }
    }

    /// Secondary code-free constructor capping active endpoints in `origin` to `max_open`.
    #[must_use]
    pub const fn new(max_open: u16, origin: B) -> Self {
        Self::with_count(max_open, 0, origin)
    }
}

impl<B: EndpointBank> EndpointBank for CappedEndpointBank<B> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        if self.open_count >= self.max_open {
            return Err(IpcFault::EndpointTableFull);
        }
        let epoch = self.origin.open_endpoint(id)?;
        self.open_count += 1;
        Ok(epoch)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        let displaced = self.origin.revoke_endpoint(id)?;
        self.open_count = self.open_count.saturating_sub(1);
        Ok(displaced)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        self.origin.route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
    }
}

/// [`EndpointBank`] decorator validating every [`EndpointOrder`] against an external [`EpochLookup`]
/// authority (such as a shared [`crate::EpochRegistry`]) prior to routing.
pub struct EpochGuardedEndpointBank<B, E> {
    epochs: E,
    origin: B,
}

impl<B, E> EpochGuardedEndpointBank<B, E> {
    /// Code-free constructor binding `epochs` lookup authority around `origin`.
    #[must_use]
    pub const fn new(epochs: E, origin: B) -> Self {
        Self { epochs, origin }
    }
}

impl<B: EndpointBank, E: EpochLookup> EndpointBank for EpochGuardedEndpointBank<B, E> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.origin.open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        self.origin.revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        if order.epoch() != self.epochs.current_epoch(order.endpoint()) {
            return Err(IpcFault::StaleEpoch);
        }
        self.origin.route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
    }
}

/// Structural [`EndpointBank`] decorator locking down post-boot [`EndpointBank::open_endpoint`] calls
/// (`Err(IpcFault::BankSealed)`) while allowing active IPC routing and revocations.
pub struct SealedEndpointBank<B> {
    origin: B,
}

impl<B> SealedEndpointBank<B> {
    /// Code-free constructor sealing `origin` against new endpoint openings.
    #[must_use]
    pub const fn new(origin: B) -> Self {
        Self { origin }
    }
}

impl<B: EndpointBank> EndpointBank for SealedEndpointBank<B> {
    fn open_endpoint(&mut self, _id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        Err(IpcFault::BankSealed)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        self.origin.revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        self.origin.route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
    }
}

/// [`EndpointBank`] decorator tallying completed [`RendezvousDirective::Deliver`] exchanges into `deliveries`.
pub struct CountedEndpointBank<'a, B> {
    deliveries: &'a mut usize,
    origin: B,
}

impl<'a, B> CountedEndpointBank<'a, B> {
    /// Code-free constructor incrementing `deliveries` on every matched IPC rendezvous.
    #[must_use]
    pub const fn new(deliveries: &'a mut usize, origin: B) -> Self {
        Self { deliveries, origin }
    }
}

impl<B: EndpointBank> EndpointBank for CountedEndpointBank<'_, B> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.origin.open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        self.origin.revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        let directive = self.origin.route(order)?;
        if matches!(directive, RendezvousDirective::Deliver { .. }) {
            *self.deliveries = self.deliveries.saturating_add(1);
        }
        Ok(directive)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
    }
}

/// Diagnostic [`EndpointBank`] decorator logging endpoint openings, revocations, and routing onto `console`.
pub struct TracedEndpointBank<B, C> {
    origin: B,
    console: C,
}

impl<B, C> TracedEndpointBank<B, C> {
    /// Code-free constructor wrapping `origin` with `[IPC  ]` diagnostics onto `console`.
    #[must_use]
    pub const fn new(origin: B, console: C) -> Self {
        Self { origin, console }
    }
}

impl<B: EndpointBank, C: Console> EndpointBank for TracedEndpointBank<B, C> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        let outcome = self.origin.open_endpoint(id);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IPC  ] "))
            .inscribe_line(format_args!("open({id}) -> {outcome:?}"));
        outcome
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        let outcome = self.origin.revoke_endpoint(id);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IPC  ] ")).inscribe_line(format_args!(
            "revoke({id}) -> displaced={:?}",
            outcome.as_ref().map(|d| d.domains().len())
        ));
        outcome
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        let outcome = self.origin.route(order);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IPC  ] "))
            .inscribe_line(format_args!("route({order}) -> {outcome:?}"));
        outcome
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.origin.purge_domain(domain);
        Scribe::new(TaggedConsole::new(&mut self.console, "[IPC  ] "))
            .inscribe_line(format_args!("purge(dom={})", domain.raw()));
    }
}

/// Envelope composing [`BoundedEndpointBank`] and [`CappedEndpointBank`] around any [`EndpointBank`].
pub struct SafeEndpointBank<B> {
    inner: BoundedEndpointBank<CappedEndpointBank<B>>,
}

impl<B> SafeEndpointBank<B> {
    const fn from_inner(inner: BoundedEndpointBank<CappedEndpointBank<B>>) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor guarding `raw` with `max_endpoints` and `max_open` ceilings.
    #[must_use]
    pub const fn new(max_endpoints: u32, max_open: u16, raw: B) -> Self {
        Self::from_inner(BoundedEndpointBank::new(
            max_endpoints,
            CappedEndpointBank::new(max_open, raw),
        ))
    }
}

impl<B: EndpointBank> EndpointBank for SafeEndpointBank<B> {
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.inner.open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        self.inner.revoke_endpoint(id)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        self.inner.route(order)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.inner.purge_domain(domain);
    }
}

struct EndpointTally {
    deliveries: usize,
    revocations: usize,
}

impl EndpointTally {
    const fn new() -> Self {
        Self {
            deliveries: 0,
            revocations: 0,
        }
    }
}

/// First-class deterministic `no_std` fake [`EndpointBank`] (`FakeEndpointBank`) for unit testing.
pub struct FakeEndpointBank<const MAX_ENDPOINTS: usize = 8, const WAIT_CAP: usize = 4> {
    inner: RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>,
    tally: EndpointTally,
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> FakeEndpointBank<MAX_ENDPOINTS, WAIT_CAP> {
    const fn from_parts(
        inner: RendezvousEndpointBank<MAX_ENDPOINTS, WAIT_CAP>,
        tally: EndpointTally,
    ) -> Self {
        Self { inner, tally }
    }

    /// Secondary code-free `const fn` constructor creating an empty fake endpoint bank.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_parts(RendezvousEndpointBank::new(), EndpointTally::new())
    }

    /// Returns completed IPC rendezvous count observed in tests.
    #[cfg(test)]
    #[must_use]
    pub const fn delivery_count(&self) -> usize {
        self.tally.deliveries
    }

    /// Returns endpoint revocations observed in tests.
    #[cfg(test)]
    #[must_use]
    pub const fn revocation_count(&self) -> usize {
        self.tally.revocations
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> Default
    for FakeEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> EpochLookup
    for FakeEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn current_epoch(&self, endpoint: EndpointId) -> RevocationEpoch {
        self.inner.current_epoch(endpoint)
    }
}

impl<const MAX_ENDPOINTS: usize, const WAIT_CAP: usize> EndpointBank
    for FakeEndpointBank<MAX_ENDPOINTS, WAIT_CAP>
{
    fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.inner.open_endpoint(id)
    }

    fn revoke_endpoint(&mut self, id: EndpointId) -> Result<DisplacedDomains, IpcFault> {
        let displaced = self.inner.revoke_endpoint(id)?;
        self.tally.revocations += 1;
        Ok(displaced)
    }

    fn route(&mut self, order: EndpointOrder) -> Result<RendezvousDirective, IpcFault> {
        let directive = self.inner.route(order)?;
        if matches!(directive, RendezvousDirective::Deliver { .. }) {
            self.tally.deliveries += 1;
        }
        Ok(directive)
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.inner.purge_domain(domain);
    }
}

/// Cohesive transactional coordinator uniting [`ProcessSpace`] and [`EndpointBank`] to execute
/// the single unified Badger OS IPC syscall (`6` registers + optional `CapTable` slot `Move`/`Freeze`).
pub struct IpcPortal<'a, R, B> {
    processes: &'a mut R,
    endpoints: &'a mut B,
}

impl<'a, R, B> IpcPortal<'a, R, B> {
    /// Code-free constructor binding `processes` and `endpoints`.
    #[must_use]
    pub const fn new(processes: &'a mut R, endpoints: &'a mut B) -> Self {
        Self {
            processes,
            endpoints,
        }
    }
}

impl<R: ProcessSpace, B: EndpointBank> IpcPortal<'_, R, B> {
    fn imbue<H: Platform>(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
        platform: &mut H,
    ) -> Result<(), IpcFault> {
        self.processes
            .advance(ProcessStep::ImbueReply { domain, payload }, platform)
            .map(|_| ())
            .map_err(IpcFault::Process)
    }

    fn transition<H: Platform>(
        &mut self,
        domain: DomainId,
        action: TaskTransition,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        match self
            .processes
            .advance(ProcessStep::Transition { domain, action }, platform)
            .map_err(IpcFault::Process)?
        {
            AdvanceOutcome::Scheduled(decision) => Ok(decision),
            _ => unreachable!("ProcessStep::Transition always yields AdvanceOutcome::Scheduled"),
        }
    }

    fn enact_transfer_rejection<H: Platform>(
        &mut self,
        exchange: ExchangePair,
        origin_step: OriginDisposition,
        target_step: TargetDisposition,
        platform: &mut H,
    ) -> Result<(), IpcFault> {
        if matches!(
            origin_step,
            OriginDisposition::ParkForReply(_) | OriginDisposition::HoldParkedForReply
        ) {
            self.endpoints.purge_domain(exchange.origin());
        }
        let rejected = SyscallPayload::ipc_error(IpcStatus::TransferRejected);
        self.imbue(exchange.origin(), rejected, platform)?;
        self.imbue(exchange.target(), rejected, platform)?;

        if matches!(
            origin_step,
            OriginDisposition::WakeBlockedOrigin | OriginDisposition::HoldParkedForReply
        ) {
            self.transition(exchange.origin(), TaskTransition::Wake, platform)?;
        }
        if matches!(target_step, TargetDisposition::WakeBlockedTarget) {
            self.transition(exchange.target(), TaskTransition::Wake, platform)?;
        }
        Ok(())
    }

    fn enact_delivery<H: Platform>(
        &mut self,
        exchange: ExchangePair,
        origin_step: OriginDisposition,
        target_step: TargetDisposition,
        active_caller: DomainId,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        let delivered = match exchange.transfer() {
            CapTransfer::None => CapTransfer::None,
            directive => {
                match self.processes.apply_capability(
                    ProcessCapOp::Transfer {
                        from: exchange.origin(),
                        to: exchange.target(),
                        directive,
                    },
                    platform,
                ) {
                    Ok(ProcessCapOutcome::Transferred(TransferOutcome::Delivered {
                        receiver_slot,
                    })) => directive.rebound(receiver_slot),
                    Ok(_) => unreachable!("non-None CapTransfer yields Delivered"),
                    Err(proc_err) => {
                        self.enact_transfer_rejection(
                            exchange,
                            origin_step,
                            target_step,
                            platform,
                        )?;
                        return Err(IpcFault::Process(proc_err));
                    }
                }
            }
        };

        self.imbue(
            exchange.target(),
            SyscallPayload::ipc_delivery(*exchange.words(), delivered),
            platform,
        )?;
        if matches!(
            origin_step,
            OriginDisposition::ContinueRunning | OriginDisposition::WakeBlockedOrigin
        ) {
            self.imbue(
                exchange.origin(),
                SyscallPayload::ipc_delivery([0; 6], CapTransfer::None),
                platform,
            )?;
        }

        let mut decision = ScheduleDecision::Unchanged(active_caller);
        // Wake blocked target BEFORE parking running `Call` origin so execution switches
        // directly from `origin -> target` in a single context switch without idling in KERNEL:
        if matches!(target_step, TargetDisposition::WakeBlockedTarget) {
            decision = self.transition(exchange.target(), TaskTransition::Wake, platform)?;
        }
        match origin_step {
            OriginDisposition::ContinueRunning | OriginDisposition::HoldParkedForReply => {}
            OriginDisposition::WakeBlockedOrigin => {
                decision = self.transition(exchange.origin(), TaskTransition::Wake, platform)?;
            }
            OriginDisposition::ParkForReply(ep) => {
                decision = self.transition(
                    exchange.origin(),
                    TaskTransition::Block(BlockReason::IpcReply(ep)),
                    platform,
                )?;
            }
        }
        Ok(decision)
    }

    /// Executes `request` from `origin` with full capability authorization, zero-copy `Move`/`Freeze`
    /// MMU updates, and `Schedule` wakeup/blocking transitions.
    pub fn execute_syscall<H: Platform>(
        &mut self,
        origin: DomainId,
        request: SyscallPayload,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        if origin == DomainId::KERNEL {
            return Err(IpcFault::KernelOriginForbidden);
        }
        let ctl = request.control();
        let verb = ctl.verb();
        if matches!(verb, IpcVerb::Receive | IpcVerb::TryReceive)
            && ctl.transfer() != CapTransfer::None
        {
            self.imbue(
                origin,
                SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                platform,
            )?;
            return Err(IpcFault::InvalidVerb);
        }
        let required = match verb.required_rights() {
            Ok(rights) => rights,
            Err(err) => {
                self.imbue(
                    origin,
                    SyscallPayload::ipc_error(IpcStatus::InvalidVerb),
                    platform,
                )?;
                return Err(err);
            }
        };

        let channel_cap = match self.processes.apply_capability(
            ProcessCapOp::AuthorizeChannel {
                domain: origin,
                channel_slot: ctl.channel(),
                required,
                transfer: ctl.transfer(),
            },
            platform,
        ) {
            Ok(ProcessCapOutcome::AuthorizedChannel(cap)) => cap,
            Ok(_) => unreachable!("AuthorizeChannel yields AuthorizedChannel"),
            Err(proc_err) => {
                self.imbue(
                    origin,
                    SyscallPayload::ipc_error(IpcStatus::InvalidCapability),
                    platform,
                )?;
                return Err(IpcFault::Process(proc_err));
            }
        };

        let directive = match self.endpoints.route(EndpointOrder::new(
            origin,
            channel_cap.endpoint(),
            channel_cap.epoch(),
            request,
        )) {
            Ok(dir) => dir,
            Err(route_err) => {
                self.imbue(
                    origin,
                    SyscallPayload::ipc_error(route_err.to_status()),
                    platform,
                )?;
                return Err(route_err);
            }
        };

        match directive {
            RendezvousDirective::CompleteInline(reply) => {
                self.imbue(origin, reply, platform)?;
                Ok(ScheduleDecision::Unchanged(origin))
            }
            RendezvousDirective::SuspendOrigin(reason) => {
                self.transition(origin, TaskTransition::Block(reason), platform)
            }
            RendezvousDirective::Deliver {
                exchange,
                origin_step,
                target_step,
            } => self.enact_delivery(exchange, origin_step, target_step, origin, platform),
        }
    }

    /// Handles an unprivileged `EL0` [`SyscallPayload`] without panicking on user-level IPC errors
    /// (which have already been imbued into the caller's status register).
    pub fn handle_user_syscall<H: Platform>(
        &mut self,
        origin: DomainId,
        request: SyscallPayload,
        platform: &mut H,
    ) -> ScheduleDecision {
        match self.execute_syscall(origin, request, platform) {
            Ok(decision) => decision,
            Err(_) => ScheduleDecision::Unchanged(origin),
        }
    }

    /// Revokes `endpoint` (`epoch` bump) and wakes all parked domains with [`IpcStatus::EndpointClosed`].
    pub fn revoke_session<H: Platform>(
        &mut self,
        endpoint: EndpointId,
        current_active: DomainId,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        let displaced = self.endpoints.revoke_endpoint(endpoint)?;
        let mut decision = ScheduleDecision::Unchanged(current_active);
        for &dom in displaced.domains() {
            self.imbue(
                dom,
                SyscallPayload::ipc_error(IpcStatus::EndpointClosed),
                platform,
            )?;
            decision = self.transition(dom, TaskTransition::Wake, platform)?;
        }
        Ok(decision)
    }

    /// Terminates `domain`, reclaims all owned pages/capabilities, and scrubs it from `endpoints`.
    pub fn terminate_process<H: Platform>(
        &mut self,
        domain: DomainId,
        reason: ExitReason,
        platform: &mut H,
    ) -> Result<ScheduleDecision, IpcFault> {
        self.endpoints.purge_domain(domain);
        self.transition(domain, TaskTransition::Terminate(reason), platform)
    }
}

struct IpcDispatch<'a, R, B> {
    portal: IpcPortal<'a, R, B>,
    active: &'a mut DomainId,
}

impl<P: Platform, R: ProcessSpace, B: EndpointBank> EventTarget<P> for IpcDispatch<'_, R, B> {
    fn on_syscall(&mut self, payload: SyscallPayload, platform: &mut P) {
        if *self.active != DomainId::KERNEL {
            let decision = self
                .portal
                .handle_user_syscall(*self.active, payload, platform);
            *self.active = decision.resulting_domain();
        }
    }

    fn on_page_fault(&mut self, fault: PageFaultRecord, platform: &mut P) {
        let outcome = self
            .portal
            .processes
            .advance(ProcessStep::ContainFault(fault), platform)
            .expect("failed to contain user fault in IpcReaction");
        if let AdvanceOutcome::FaultContained(contained) = outcome {
            self.portal.endpoints.purge_domain(contained.culprit());
            *self.active = contained.decision().resulting_domain();
        }
    }

    fn on_timer_tick(&mut self, delta_ns: u64, platform: &mut P) {
        if let AdvanceOutcome::Scheduled(decision) = self
            .portal
            .processes
            .advance(ProcessStep::Tick { delta_ns }, platform)
            .expect("failed to advance preemptive tick in IpcReaction")
        {
            *self.active = decision.resulting_domain();
        }
    }
}

/// Composable [`Reaction`] decorator driving unified `EL0` IPC syscalls, preemptive scheduling ticks,
/// and crash containment across a [`ProcessSpace`] and [`EndpointBank`] with zero external `match` blocks.
pub struct IpcReaction<R, B, Next> {
    processes: R,
    endpoints: B,
    active: DomainId,
    origin: Next,
}

impl<R, B, Next> IpcReaction<R, B, Next> {
    /// Primary code-free constructor binding `processes`, `endpoints`, `active`, and `origin`.
    #[must_use]
    pub const fn with_active(processes: R, endpoints: B, active: DomainId, origin: Next) -> Self {
        Self {
            processes,
            endpoints,
            active,
            origin,
        }
    }

    /// Secondary code-free constructor starting in [`DomainId::KERNEL`].
    #[must_use]
    pub const fn new(processes: R, endpoints: B, origin: Next) -> Self {
        Self::with_active(processes, endpoints, DomainId::KERNEL, origin)
    }

    /// Returns the currently scheduled [`DomainId`] tracked by this reaction.
    #[must_use]
    pub const fn active_domain(&self) -> DomainId {
        self.active
    }
}

impl<R: ProcessSpace, B: EndpointBank, Next> IpcReaction<R, B, Next> {
    /// Opens an IPC endpoint on the underlying [`EndpointBank`].
    pub fn open_endpoint(&mut self, id: EndpointId) -> Result<RevocationEpoch, IpcFault> {
        self.endpoints.open_endpoint(id)
    }

    /// Revokes `id` and wakes any blocked domains with [`IpcStatus::EndpointClosed`].
    pub fn revoke_endpoint<P: Platform>(
        &mut self,
        id: EndpointId,
        platform: &mut P,
    ) -> Result<ScheduleDecision, IpcFault> {
        let decision = IpcPortal::new(&mut self.processes, &mut self.endpoints).revoke_session(
            id,
            self.active,
            platform,
        )?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }

    /// Spawns `blueprint` into the managed [`ProcessSpace`] and updates the active domain.
    pub fn spawn<P: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut P,
    ) -> Result<ScheduleDecision, ProcessFault> {
        let decision = self.processes.spawn(blueprint, platform)?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }

    /// Applies `op` (`AllocateAndMap`, `MapSlot`, `FreezeAndRemap`, or `Unmap`) to `domain`.
    pub fn apply_memory<P: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut P,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.processes.apply_memory(domain, op, platform)
    }

    /// Applies `op` (`Grant`, `AuthorizeChannel`, or `Transfer`) on `platform`.
    pub fn apply_capability<P: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut P,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.processes.apply_capability(op, platform)
    }

    /// Terminates `domain`, reclaims all owned resources, scrubs endpoint queues, and updates active domain.
    pub fn terminate<P: Platform>(
        &mut self,
        domain: DomainId,
        reason: ExitReason,
        platform: &mut P,
    ) -> Result<ScheduleDecision, IpcFault> {
        let decision = IpcPortal::new(&mut self.processes, &mut self.endpoints)
            .terminate_process(domain, reason, platform)?;
        self.active = decision.resulting_domain();
        Ok(decision)
    }
}

impl<R: ProcessSpace, B: EndpointBank, Next: Reaction> Reaction for IpcReaction<R, B, Next> {
    fn react(&mut self, event: KernelEvent, mut platform: &mut dyn Platform) {
        self.origin.react(event, platform);
        event.deliver(
            &mut platform,
            &mut IpcDispatch {
                portal: IpcPortal::new(&mut self.processes, &mut self.endpoints),
                active: &mut self.active,
            },
        );
    }
}

impl<R, B, Next: TimeSource> TimeSource for IpcReaction<R, B, Next> {
    fn uptime(&self) -> MonotonicClock {
        self.origin.uptime()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::captable::{Capability, ChannelCap, SandboxProfile};
    use crate::console::FakeConsole;
    use crate::context::TaskBootstrap;
    use crate::domain::{CapSlot, FrameAddress, PageAccess, VirtualPage};
    use crate::event::{AccessAttempt, FaultKind};
    use crate::frame::FrameSpan;
    use crate::platform::{CheckedMmuPlatform, FakePlatform, KernelIntent};
    use crate::process::{FakeProcessSpace, SafeProcessSpace};
    use crate::quota::{CpuQuota, ProcessQuota, RamQuota};
    use crate::reaction::CoreReaction;
    use crate::schedule::ProcessSpec;
    use crate::timer::TimerQuantum;

    fn sample_blueprint(domain: u16, profile: SandboxProfile, ram_pages: u16) -> ProcessBlueprint {
        let dom = DomainId::new(domain);
        let boot = TaskBootstrap::new(dom, 0x0040_0000, 0x0040_2000, u64::from(domain)).unwrap();
        let slice = TimerQuantum::from_millis(10).unwrap();
        let period = TimerQuantum::from_millis(40).unwrap();
        let quota = ProcessQuota::new(
            slice,
            CpuQuota::unbounded(period),
            RamQuota::from_pages(ram_pages).unwrap(),
        )
        .unwrap();
        ProcessBlueprint::new(profile, 8, ProcessSpec::new(boot, quota))
    }

    #[test]
    fn safe_sealed_epoch_guarded_counted_and_traced_endpoint_bank_decorators_compose() {
        use crate::captable::EpochRegistry;

        let mut log = FakeConsole::<2048>::new();
        let mut deliveries = 0;
        let mut epochs = EpochRegistry::<4>::new();

        {
            let mut traced =
                TracedEndpointBank::new(RendezvousEndpointBank::<4, 4>::new(), &mut log);
            let mut counted =
                CountedEndpointBank::new(&mut deliveries, &mut traced as &mut dyn EndpointBank);
            let mut bank = SafeEndpointBank::new(8, 2, &mut counted as &mut dyn EndpointBank);

            // Out-of-bounds EndpointId (8 >= 8) rejected by BoundedEndpointBank:
            assert_eq!(
                bank.open_endpoint(EndpointId::new(8)),
                Err(IpcFault::InvalidEndpoint)
            );

            let ep0 = EndpointId::new(0);
            let ep1 = EndpointId::new(1);
            assert_eq!(bank.open_endpoint(ep0), Ok(RevocationEpoch::INITIAL));
            assert_eq!(bank.open_endpoint(ep1), Ok(RevocationEpoch::INITIAL));

            // CappedEndpointBank limit of 2 reached:
            assert_eq!(
                bank.open_endpoint(EndpointId::new(2)),
                Err(IpcFault::EndpointTableFull)
            );

            // SealedEndpointBank blocks new openings while routing active endpoints:
            let mut sealed = SealedEndpointBank::new(&mut bank);
            assert_eq!(
                sealed.open_endpoint(EndpointId::new(3)),
                Err(IpcFault::BankSealed)
            );

            let dom1 = DomainId::new(1);
            let dom2 = DomainId::new(2);
            let recv_req = SyscallPayload::ipc_request(
                IpcVerb::Receive,
                CapSlot::new(0),
                [0; 6],
                CapTransfer::None,
            );
            assert_eq!(
                sealed.route(EndpointOrder::new(
                    dom2,
                    ep0,
                    RevocationEpoch::INITIAL,
                    recv_req
                )),
                Ok(RendezvousDirective::SuspendOrigin(BlockReason::IpcRecv(
                    ep0
                )))
            );

            let send_req = SyscallPayload::ipc_request(
                IpcVerb::Send,
                CapSlot::new(0),
                [11, 22, 33, 44, 55, 66],
                CapTransfer::None,
            );
            assert!(matches!(
                EpochGuardedEndpointBank::new(&epochs, &mut sealed).route(EndpointOrder::new(
                    dom1,
                    ep0,
                    RevocationEpoch::INITIAL,
                    send_req,
                )),
                Ok(RendezvousDirective::Deliver { .. })
            ));

            // Bumping external EpochRegistry invalidates older capability epoch via EpochGuardedEndpointBank:
            let _ = epochs.bump_epoch(ep0);
            assert_eq!(
                EpochGuardedEndpointBank::new(&epochs, &mut sealed).route(EndpointOrder::new(
                    dom1,
                    ep0,
                    RevocationEpoch::INITIAL,
                    send_req,
                )),
                Err(IpcFault::StaleEpoch)
            );
        }

        assert_eq!(deliveries, 1);
        assert!(log.text().unwrap().contains("[IPC  ] open("));
    }

    #[test]
    fn unified_ipc_call_reply_move_freeze_and_session_revocation_preserve_invariants() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw_plat = FakePlatform::<8, 64>::new("aarch64", "EL1", caps);
        let mut platform = CheckedMmuPlatform::<_, 16>::new(&mut raw_plat);

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7000_0000).unwrap(), 6);
        let processes = SafeProcessSpace::new(8, 4, FakeProcessSpace::<4, 8, 6>::new(span));
        let mut endpoints = FakeEndpointBank::<4, 4>::new();
        let ep = EndpointId::new(1);
        let epoch0 = endpoints.open_endpoint(ep).unwrap();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_aligned(0x0090_0000).unwrap();

        let mut reaction = IpcReaction::new(processes, &mut endpoints, CoreReaction::new());
        // Spawn dom1 (client, becomes Running) & dom2 (server, Ready):
        assert_eq!(
            reaction.spawn(
                sample_blueprint(1, SandboxProfile::APPLICATION, 2),
                &mut platform
            ),
            Ok(ScheduleDecision::SwitchTo(dom1))
        );
        assert_eq!(
            reaction.spawn(
                sample_blueprint(2, SandboxProfile::APPLICATION, 2),
                &mut platform
            ),
            Ok(ScheduleDecision::Unchanged(dom1))
        );

        // Grant Bidirectional ChannelCaps on ep(1) to both dom1 and dom2:
        let ProcessCapOutcome::Granted(cli_ch) = reaction
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch0,
                    )),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };
        let ProcessCapOutcome::Granted(srv_ch) = reaction
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom2,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch0,
                    )),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };

        // Allocate & map an Exclusive 4 KiB envelope page in dom1:
        let ProcessMemoryOutcome::Allocated(env_page) = reaction
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };

        // Non-blocking TryReceive on dom1 returns WouldBlock inline without context switch:
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::TryReceive,
                cli_ch,
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );

        // 1. Client dom1 invokes synchronous Call with 6 words + zero-copy Move(env_page.slot()):
        // Since dom2 hasn't called Receive yet, dom1 suspends and CPU switches directly to dom2!
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Call,
                cli_ch,
                [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
                CapTransfer::Move(env_page.slot()),
            )),
            &mut platform,
        );

        // 2. Server dom2 invokes Receive -> atomically unmaps dom1's vpage, transfers Exclusive PageCap
        // into dom2's CapTable (slot 1), and imbues the 6 words + Move(slot 1) into dom2 while dom1 stays parked!
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Receive,
                srv_ch,
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );

        // Verify CheckedMmuPlatform allows dom2 to map the moved Exclusive frame ReadWrite
        // (proving dom1's ReadWrite mapping was automatically unmapped!):
        let srv_moved_slot = CapSlot::new(1);
        assert_eq!(
            reaction.apply_memory(
                dom2,
                ProcessMemoryOp::MapSlot {
                    slot: srv_moved_slot,
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            ),
            Ok(ProcessMemoryOutcome::Mapped(env_page.frame()))
        );

        // 3. Server dom2 invokes Reply with 6 response words + Freeze(srv_moved_slot):
        // Automatically downgrades dom2's ReadWrite mapping to ReadOnly, shares Frozen PageCap back
        // into dom1, and wakes dom1!
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Reply,
                srv_ch,
                [1, 2, 3, 4, 5, 6],
                CapTransfer::Freeze(srv_moved_slot),
            )),
            &mut platform,
        );

        // dom1 can now map the returned Frozen slot ReadOnly alongside dom2's downgraded ReadOnly mapping:
        let cli_returned_slot = env_page.slot();
        assert_eq!(
            reaction.apply_memory(
                dom1,
                ProcessMemoryOp::MapSlot {
                    slot: cli_returned_slot,
                    vpage,
                    access: PageAccess::ReadOnly,
                },
                &mut platform,
            ),
            Ok(ProcessMemoryOutcome::Mapped(env_page.frame()))
        );

        // 4. Server dom2 blocks on Receive, then supervisor revokes session ep(1):
        // Wakes dom2 with EndpointClosed and bumps epoch so stale ChannelCaps are rejected!
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Receive,
                srv_ch,
                [0; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );
        reaction.revoke_endpoint(ep, &mut platform).unwrap();
        let epoch1 = reaction.open_endpoint(ep).unwrap();
        assert_eq!(epoch1, epoch0.next());

        // Stale epoch0 ChannelCap in dom1 is immediately rejected with EndpointClosed imbued:
        reaction.react(
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::TrySend,
                cli_ch,
                [9; 6],
                CapTransfer::None,
            )),
            &mut platform,
        );

        // Crash containment purges dead domains cleanly without panicking:
        reaction.react(
            KernelEvent::PageFault(PageFaultRecord::new(
                0xdead,
                AccessAttempt::Read,
                FaultKind::Unmapped,
            )),
            &mut platform,
        );
        let _ = platform;

        assert!(raw_plat
            .recorded_intents()
            .contains(&KernelIntent::ImbueRegisters {
                domain: dom1,
                payload: SyscallPayload::ipc_error(IpcStatus::EndpointClosed),
            }));
        assert_eq!(endpoints.delivery_count(), 2);
        assert_eq!(endpoints.revocation_count(), 1);
    }
}
