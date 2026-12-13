use core::fmt;

use crate::captable::{
    AllocatedPageCap, ArrayCapTable, CapExchange, CapFault, CapTable, Capability, ChannelCap,
    ChannelRights, DmaCap, DmaStreamId, DomainCapPortal, DomainRealm, PageCap, PageRights,
    RevokeDisposition, SafeCapTable, SandboxProfile, TransferOutcome,
};
use crate::console::{Console, Scribe, TaggedConsole};
use crate::domain::{
    CapSlot, CapTransfer, DomainId, FrameAddress, IrqLine, PageAccess, SyscallPayload, VirtualPage,
};
use crate::event::PageFaultRecord;
use crate::frame::{ContiguousFramePool, FrameSpan};
use crate::ownership::{
    FrameDisposition, MemoryFault, OwnedPageSpace, OwnershipTransition, PageSpace,
};
use crate::platform::{KernelIntent, Platform, PlatformFault};
use crate::quarantine::{
    DmaFrameGuard, DmaPin, QuarantineFault, QuarantinedFrames, StreamResetProof,
};
use crate::quota::{ProcessQuotaPageSpace, QuotaFault};
use crate::schedule::{
    ExitReason, FaultOutcome, ProcessSpec, RoundRobinSchedule, Schedule, ScheduleDecision,
    ScheduleFault, TaskTransition,
};

/// Cohesive spawn blueprint pairing a [`SandboxProfile`], capability slot ceiling, and [`ProcessSpec`].
///
/// Replaces multi-argument procedural `spawn(...)` signatures with a single immutable value object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessBlueprint {
    profile: SandboxProfile,
    cap_quota: u16,
    spec: ProcessSpec,
}

impl ProcessBlueprint {
    /// Primary code-free constructor binding `profile`, `cap_quota`, and `spec`.
    #[must_use]
    pub const fn new(profile: SandboxProfile, cap_quota: u16, spec: ProcessSpec) -> Self {
        Self {
            profile,
            cap_quota,
            spec,
        }
    }

    /// Returns the least-privilege [`SandboxProfile`].
    #[must_use]
    pub const fn profile(self) -> SandboxProfile {
        self.profile
    }

    /// Returns the maximum simultaneous capability slots permitted for this process.
    #[must_use]
    pub const fn cap_quota(self) -> u16 {
        self.cap_quota
    }

    /// Returns the scheduling and CPU/RAM quota [`ProcessSpec`].
    #[must_use]
    pub const fn spec(self) -> ProcessSpec {
        self.spec
    }

    /// Returns the target user [`DomainId`].
    #[must_use]
    pub const fn domain(self) -> DomainId {
        self.spec.domain()
    }
}

impl fmt::Display for ProcessBlueprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} caps={}", self.spec, self.cap_quota)
    }
}

/// Virtual-memory and `PageCap` operation applied to an admitted process via [`ProcessSpace::apply_memory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessMemoryOp {
    /// Allocates a fresh `Exclusive` physical frame against the process's [`crate::RamQuota`],
    /// grants its [`crate::PageCap`], and maps it at `vpage` with `access`.
    AllocateAndMap {
        vpage: VirtualPage,
        access: PageAccess,
    },
    /// Maps an existing `PageCap` held at `slot` (such as a page received via zero-copy IPC `Move`
    /// or `Freeze`) at `vpage` with `access`.
    MapSlot {
        slot: CapSlot,
        vpage: VirtualPage,
        access: PageAccess,
    },
    /// Freezes `slot` (`Exclusive -> Frozen`) and remaps `vpage` with immutable `access`
    /// (`ReadExecute` for `EL0` `W^X` code or `ReadOnly` for read-only data).
    FreezeAndRemap {
        slot: CapSlot,
        vpage: VirtualPage,
        access: PageAccess,
    },
    /// Maps the `frame_offset`-th 4 KiB peripheral register frame of an [`crate::MmioCap`] at
    /// `slot` into `vpage` strictly as non-executable [`PageAccess::DeviceMmio`].
    MapMmio {
        slot: CapSlot,
        frame_offset: usize,
        vpage: VirtualPage,
    },
    /// Unmaps `vpage` from the process's user page table without revoking its `PageCap`.
    Unmap { vpage: VirtualPage },
}

impl ProcessMemoryOp {
    /// Verifies that this memory operation obeys Badger OS's `W^X` `Exclusive -> Frozen` lifecycle:
    /// `AllocateAndMap` maps non-executable RAM, `MapSlot` maps non-MMIO RAM, `FreezeAndRemap`
    /// remaps strictly immutable (`ReadExecute` or `ReadOnly`) RAM, and `MapMmio` maps strictly
    /// non-executable `DeviceMmio`.
    pub const fn validate_wx_lifecycle(self) -> Result<(), ProcessFault> {
        match self {
            Self::AllocateAndMap {
                access: PageAccess::ReadWrite | PageAccess::ReadOnly,
                ..
            }
            | Self::MapSlot {
                access: PageAccess::ReadWrite | PageAccess::ReadOnly | PageAccess::ReadExecute,
                ..
            }
            | Self::FreezeAndRemap {
                access: PageAccess::ReadExecute | PageAccess::ReadOnly,
                ..
            }
            | Self::MapMmio { .. }
            | Self::Unmap { .. } => Ok(()),
            Self::AllocateAndMap {
                access: PageAccess::ReadExecute | PageAccess::DeviceMmio,
                ..
            }
            | Self::MapSlot {
                access: PageAccess::DeviceMmio,
                ..
            }
            | Self::FreezeAndRemap {
                access: PageAccess::ReadWrite | PageAccess::DeviceMmio,
                ..
            } => Err(ProcessFault::Capability(CapFault::InsufficientRights)),
        }
    }
}

impl fmt::Display for ProcessMemoryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AllocateAndMap { vpage, access } => {
                write!(f, "alloc_map(vpage={:#x}, {access})", vpage.raw())
            }
            Self::MapSlot {
                slot,
                vpage,
                access,
            } => write!(
                f,
                "map_slot(slot={}, vpage={:#x}, {access})",
                slot.index(),
                vpage.raw()
            ),
            Self::FreezeAndRemap {
                slot,
                vpage,
                access,
            } => write!(
                f,
                "freeze_remap(slot={}, vpage={:#x}, {access})",
                slot.index(),
                vpage.raw()
            ),
            Self::MapMmio {
                slot,
                frame_offset,
                vpage,
            } => write!(
                f,
                "map_mmio(slot={}, off={}, vpage={:#x})",
                slot.index(),
                frame_offset,
                vpage.raw()
            ),
            Self::Unmap { vpage } => write!(f, "unmap(vpage={:#x})", vpage.raw()),
        }
    }
}

/// Typed outcome returned by [`ProcessSpace::apply_memory`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessMemoryOutcome {
    /// Fresh `Exclusive` page allocated, granted into `slot`, and mapped into `TTBR0`.
    Allocated(AllocatedPageCap),
    /// Existing `PageCap` mapped at physical `FrameAddress`.
    Mapped(FrameAddress),
    /// Existing `PageCap` frozen into immutable `Frozen` state at physical `FrameAddress`.
    Frozen(FrameAddress),
    /// Virtual page unmapped from `TTBR0`.
    Unmapped,
}

/// Capability-table operation executed across [`ProcessSpace::apply_capability`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessCapOp {
    /// Grants a non-page [`Capability`] into `domain`'s [`SafeCapTable`].
    Grant { domain: DomainId, cap: Capability },
    /// Verifies `channel_slot` in `domain` holds [`ChannelCap`] with `required` rights and pre-validates `transfer`.
    AuthorizeChannel {
        domain: DomainId,
        channel_slot: CapSlot,
        required: ChannelRights,
        transfer: CapTransfer,
    },
    /// Verifies `irq_slot` in `domain` holds an [`crate::IrqCap`] and resolves its [`IrqLine`].
    AuthorizeIrq { domain: DomainId, irq_slot: CapSlot },
    /// Verifies `dma_slot` in `domain` holds a [`DmaCap`] and resolves its stream and page ceiling.
    AuthorizeDma { domain: DomainId, dma_slot: CapSlot },
    /// Atomically transfers (`Move` or `Freeze`) a capability from `from` to `to`, automatically
    /// unmapping `Move`d pages or downgrading `Freeze`d pages to `ReadOnly` in `from`'s MMU realm.
    Transfer {
        from: DomainId,
        to: DomainId,
        directive: CapTransfer,
    },
}

impl fmt::Display for ProcessCapOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grant { domain, cap } => write!(f, "grant(dom={}, {cap})", domain.raw()),
            Self::AuthorizeChannel {
                domain,
                channel_slot,
                required,
                transfer,
            } => write!(
                f,
                "auth_chan(dom={}, slot={}, {required}, {transfer})",
                domain.raw(),
                channel_slot.index()
            ),
            Self::AuthorizeIrq { domain, irq_slot } => write!(
                f,
                "auth_irq(dom={}, slot={})",
                domain.raw(),
                irq_slot.index()
            ),
            Self::AuthorizeDma { domain, dma_slot } => write!(
                f,
                "auth_dma(dom={}, slot={})",
                domain.raw(),
                dma_slot.index()
            ),
            Self::Transfer {
                from,
                to,
                directive,
            } => write!(f, "transfer({} -> {}, {directive})", from.raw(), to.raw()),
        }
    }
}

/// Typed outcome returned by [`ProcessSpace::apply_capability`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessCapOutcome {
    /// Capability admitted at local [`CapSlot`].
    Granted(CapSlot),
    /// Verified [`ChannelCap`] resolved for an IPC syscall.
    AuthorizedChannel(ChannelCap),
    /// Verified [`IrqLine`] resolved from an [`crate::IrqCap`] for driver IRQ syscalls.
    AuthorizedIrq(IrqLine),
    /// Verified [`DmaCap`] resolved for controlled SoC DMA or IOMMU operations.
    AuthorizedDma(DmaCap),
    /// Cross-process capability transfer completed with [`TransferOutcome`].
    Transferred(TransferOutcome),
}

/// Runtime execution or lifecycle step applied to [`ProcessSpace::advance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessStep {
    /// Advances preemptive timekeeping by `delta_ns` and enacts any resulting context switch.
    Tick { delta_ns: u64 },
    /// Applies `action` (`Yield`, `Block`, `Wake`, or `Terminate` with full resource reclamation) to `domain`.
    Transition {
        domain: DomainId,
        action: TaskTransition,
    },
    /// Writes a 6-word + [`CapTransfer`] ABI reply payload into `domain`'s saved `EL0` context.
    ImbueReply {
        domain: DomainId,
        payload: SyscallPayload,
    },
    /// Contains a synchronous user-space fault by terminating strictly the active culprit process,
    /// unmapping its pages, revoking its capabilities, and reclaiming all owned frames.
    ContainFault(PageFaultRecord),
}

impl fmt::Display for ProcessStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tick { delta_ns } => write!(f, "tick({delta_ns}ns)"),
            Self::Transition { domain, action } => {
                write!(f, "transition(dom={}, {action})", domain.raw())
            }
            Self::ImbueReply { domain, payload } => write!(
                f,
                "imbue_reply(dom={}, w0={:#x})",
                domain.raw(),
                payload.words()[0]
            ),
            Self::ContainFault(fault) => write!(f, "contain_fault({fault})"),
        }
    }
}

/// Typed outcome returned by [`ProcessSpace::advance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdvanceOutcome {
    /// Scheduling tick or task transition enacted [`ScheduleDecision`].
    Scheduled(ScheduleDecision),
    /// ABI reply registers imbued into target process frame.
    Imbued,
    /// Active user process crashed synchronously and was isolated via [`FaultOutcome`].
    FaultContained(FaultOutcome),
    /// Synchronous fault arrived while [`DomainId::KERNEL`] was idle (`no-op`).
    IdleFaultIgnored,
}

/// Combined failure across process admission, capability tables, quotas, MMU intents, and scheduling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessFault {
    /// Scheduling invariant or table limit rejected the operation.
    Schedule(ScheduleFault),
    /// Per-process [`CapTable`] rejected the operation.
    Capability(CapFault),
    /// Per-process [`crate::RamQuota`] registration failed.
    Quota(QuotaFault),
    /// [`PageSpace`] frame allocation or ownership transition failed.
    Memory(MemoryFault),
    /// [`Platform`] rejected an architectural MMU or context intent.
    Platform(PlatformFault),
    /// Process space has been locked against post-bootstrap `spawn` calls by [`SealedProcessSpace`].
    SpaceSealed,
    /// Process's fixed-capacity mapped virtual-page tracking table is full.
    MappingLimitReached,
    /// Kernel DMA quarantine rejected a DMA pin, unpin, reset reclamation, or stream rebind.
    Quarantine(QuarantineFault),
}

/// Getter-free 4-method multi-process isolation contract (`< 5` methods per *Elegant Objects* §3.1).
///
/// Unites preemptive scheduling, per-process CPU/RAM quotas, and per-process `CapTable`s behind
/// four cohesive command methods so [`ProcessTable`] composes cleanly with [`BoundedProcessSpace`],
/// [`CappedProcessSpace`], [`SealedProcessSpace`], [`CountedProcessSpace`], [`TracedProcessSpace`],
/// and the [`SafeProcessSpace`] envelope.
pub trait ProcessSpace {
    /// Admits and spawns a new isolated user process from `blueprint` onto `platform`.
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault>;

    /// Executes `op` (`AllocateAndMap` or `FreezeAndRemap`) for `domain` on `platform`.
    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault>;

    /// Executes `op` (`Grant`, `AuthorizeChannel`, or cross-domain `Transfer`) on `platform`.
    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault>;

    /// Advances preemptive execution, transitions, ABI replies, or fault containment on `platform`.
    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault>;
}

impl<R: ProcessSpace + ?Sized> ProcessSpace for &mut R {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        (**self).spawn(blueprint, platform)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        (**self).apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        (**self).apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        (**self).advance(step, platform)
    }
}

/// Process-scoped DMA pinning and crash-quarantine lifecycle contract (`< 5` methods per
/// *Elegant Objects* §3.1).
///
/// Implemented by [`ProcessTable`] when its underlying [`PageSpace`] implements [`DmaFrameGuard`]
/// (such as [`crate::DmaGuardedPageSpace`]) and forwarded transparently through [`SafeProcessSpace`]
/// and all [`ProcessSpace`] decorators.
pub trait ProcessDma {
    /// Pins `domain`'s `Exclusive` page at `page_slot` as DMA-active under its `DmaCap` at `dma_slot`.
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault>;

    /// Unpins `domain`'s DMA-active page at `page_slot` after clean hardware DMA completion.
    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault>;

    /// Reclaims all quarantined physical frames of `proof.stream()` back into the [`crate::FramePool`]
    /// after a verified hardware device reset.
    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault>;

    /// Hands all quarantined physical frames of `domain`'s `DmaCap` stream directly back to the
    /// restarted driver instance `domain`, charging its [`crate::RamQuota`] and granting `PageCap`s.
    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault>;
}

impl<R: ProcessDma + ?Sized> ProcessDma for &mut R {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        (**self).pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        (**self).unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        (**self).reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        (**self).rebind_dma_stream(domain, dma_slot)
    }
}

#[derive(Clone, Copy)]
struct MappedPageEntry {
    vpage: VirtualPage,
    frame: FrameAddress,
    access: PageAccess,
}

impl MappedPageEntry {
    const PLACEHOLDER: Self = Self {
        vpage: VirtualPage::NULL,
        frame: FrameAddress::from_frame_index(0),
        access: PageAccess::ReadOnly,
    };

    const fn new(vpage: VirtualPage, frame: FrameAddress, access: PageAccess) -> Self {
        Self {
            vpage,
            frame,
            access,
        }
    }
}

struct MappedPageSet<const MAX_PAGES: usize> {
    entries: [MappedPageEntry; MAX_PAGES],
    len: usize,
}

impl<const MAX_PAGES: usize> MappedPageSet<MAX_PAGES> {
    const fn new() -> Self {
        Self {
            entries: [MappedPageEntry::PLACEHOLDER; MAX_PAGES],
            len: 0,
        }
    }

    fn index_of(&self, vpage: VirtualPage) -> Option<usize> {
        self.entries[..self.len]
            .iter()
            .position(|entry| entry.vpage == vpage)
    }

    fn has_vpage(&self, vpage: VirtualPage) -> bool {
        self.index_of(vpage).is_some()
    }

    fn upsert(&mut self, entry: MappedPageEntry) -> Result<(), ProcessFault> {
        if let Some(idx) = self.index_of(entry.vpage) {
            self.entries[idx] = entry;
            return Ok(());
        }
        if self.len >= MAX_PAGES {
            return Err(ProcessFault::MappingLimitReached);
        }
        self.entries[self.len] = entry;
        self.len += 1;
        Ok(())
    }

    fn remove_vpage(&mut self, vpage: VirtualPage) -> bool {
        let Some(idx) = self.index_of(vpage) else {
            return false;
        };
        self.len -= 1;
        self.entries[idx] = self.entries[self.len];
        true
    }

    fn pop_last(&mut self) -> Option<MappedPageEntry> {
        if self.len == 0 {
            None
        } else {
            self.len -= 1;
            Some(self.entries[self.len])
        }
    }

    fn unmap_frame_on<H: Platform>(
        &mut self,
        domain: DomainId,
        frame: FrameAddress,
        platform: &mut H,
    ) -> Result<(), ProcessFault> {
        let mut idx = 0;
        while idx < self.len {
            if self.entries[idx].frame == frame {
                let vpage = self.entries[idx].vpage;
                platform
                    .apply(KernelIntent::UnmapPage {
                        domain,
                        page: vpage,
                    })
                    .map_err(ProcessFault::Platform)?;
                self.len -= 1;
                self.entries[idx] = self.entries[self.len];
            } else {
                idx += 1;
            }
        }
        Ok(())
    }

    fn downgrade_writable_frame_on<H: Platform>(
        &mut self,
        domain: DomainId,
        frame: FrameAddress,
        platform: &mut H,
    ) -> Result<(), ProcessFault> {
        for idx in 0..self.len {
            if self.entries[idx].frame == frame && self.entries[idx].access == PageAccess::ReadWrite
            {
                platform
                    .apply(KernelIntent::MapPage {
                        domain,
                        page: self.entries[idx].vpage,
                        frame,
                        access: PageAccess::ReadOnly,
                    })
                    .map_err(ProcessFault::Platform)?;
                self.entries[idx].access = PageAccess::ReadOnly;
            }
        }
        Ok(())
    }
}

struct ProcessRecord<const MAX_CAPS: usize, const MAX_PAGES: usize> {
    domain: DomainId,
    caps: SafeCapTable<ArrayCapTable<MAX_CAPS>>,
    mapped: MappedPageSet<MAX_PAGES>,
}

impl<const MAX_CAPS: usize, const MAX_PAGES: usize> ProcessRecord<MAX_CAPS, MAX_PAGES> {
    fn retains_frame(&self, frame: FrameAddress) -> bool {
        let limit = MAX_CAPS.min(u16::MAX as usize) as u16;
        for raw in 0..limit {
            if let Ok(Capability::Page(page_cap)) = self.caps.resolve(CapSlot::new(raw)) {
                if page_cap.frame() == frame {
                    return true;
                }
            }
        }
        false
    }
}

struct ProcessPair<'a, const MAX_CAPS: usize, const MAX_PAGES: usize> {
    from: &'a mut ProcessRecord<MAX_CAPS, MAX_PAGES>,
    to: &'a mut ProcessRecord<MAX_CAPS, MAX_PAGES>,
}

struct ProcessSlotBank<const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_PAGES: usize> {
    entries: [Option<ProcessRecord<MAX_CAPS, MAX_PAGES>>; MAX_PROCS],
    count: usize,
}

impl<const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_PAGES: usize>
    ProcessSlotBank<MAX_PROCS, MAX_CAPS, MAX_PAGES>
{
    const fn new() -> Self {
        Self {
            entries: [const { None }; MAX_PROCS],
            count: 0,
        }
    }

    fn slot_of(&self, domain: DomainId) -> Option<usize> {
        self.entries
            .iter()
            .position(|slot| matches!(slot, Some(rec) if rec.domain == domain))
    }

    fn insert(&mut self, record: ProcessRecord<MAX_CAPS, MAX_PAGES>) -> Result<(), ProcessFault> {
        if self.slot_of(record.domain).is_some() {
            return Err(ProcessFault::Schedule(ScheduleFault::DuplicateDomain));
        }
        let free_idx = self
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(ProcessFault::Schedule(ScheduleFault::TaskTableFull))?;
        self.entries[free_idx] = Some(record);
        self.count += 1;
        Ok(())
    }

    fn get_mut(&mut self, domain: DomainId) -> Option<&mut ProcessRecord<MAX_CAPS, MAX_PAGES>> {
        let idx = self.slot_of(domain)?;
        self.entries[idx].as_mut()
    }

    fn pair_mut(
        &mut self,
        from: DomainId,
        to: DomainId,
    ) -> Result<ProcessPair<'_, MAX_CAPS, MAX_PAGES>, ProcessFault> {
        let i = self
            .slot_of(from)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        let j = self
            .slot_of(to)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        if i == j {
            return Err(ProcessFault::Capability(CapFault::SelfTransferForbidden));
        }
        if i < j {
            let (left, right) = self.entries.split_at_mut(j);
            Ok(ProcessPair {
                from: left[i].as_mut().expect("verified slot i"),
                to: right[0].as_mut().expect("verified slot j"),
            })
        } else {
            let (left, right) = self.entries.split_at_mut(i);
            Ok(ProcessPair {
                from: right[0].as_mut().expect("verified slot i"),
                to: left[j].as_mut().expect("verified slot j"),
            })
        }
    }

    fn remove(
        &mut self,
        domain: DomainId,
    ) -> Result<ProcessRecord<MAX_CAPS, MAX_PAGES>, ProcessFault> {
        let idx = self
            .slot_of(domain)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        let removed = self.entries[idx].take().expect("verified process slot");
        self.count -= 1;
        Ok(removed)
    }
}

/// Deduplicating set of hardware DMA streams quiesced during a single process teardown.
///
/// If a process somehow held more than `N` distinct active DMA streams, `should_emit`
/// fails safe by returning `true` so a hardware [`KernelIntent::QuiesceDma`] command is
/// never silently dropped.
struct QuiescedStreamSet<const N: usize> {
    streams: [DmaStreamId; N],
    len: usize,
}

impl<const N: usize> QuiescedStreamSet<N> {
    const fn new() -> Self {
        Self {
            streams: [DmaStreamId::new(0); N],
            len: 0,
        }
    }

    fn should_emit(&mut self, stream: DmaStreamId) -> bool {
        if self.streams[..self.len].contains(&stream) {
            return false;
        }
        if self.len < N {
            self.streams[self.len] = stream;
            self.len += 1;
        }
        true
    }
}

/// Concrete `no_std` [`ProcessSpace`] uniting a preemptive [`Schedule`], per-process
/// [`ProcessQuotaPageSpace`] (`RamQuota`), and per-process [`SafeCapTable`]s with automatic
/// zero-leak MMU unmapping, capability revocation, and physical frame reclamation on exit/crash.
pub struct ProcessTable<
    S,
    P,
    const MAX_PROCS: usize,
    const MAX_CAPS: usize,
    const MAX_PAGES: usize = MAX_CAPS,
> {
    schedule: S,
    space: ProcessQuotaPageSpace<P, MAX_PROCS>,
    procs: ProcessSlotBank<MAX_PROCS, MAX_CAPS, MAX_PAGES>,
}

impl<S, P, const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_PAGES: usize>
    ProcessTable<S, P, MAX_PROCS, MAX_CAPS, MAX_PAGES>
{
    const fn from_parts(
        schedule: S,
        space: ProcessQuotaPageSpace<P, MAX_PROCS>,
        procs: ProcessSlotBank<MAX_PROCS, MAX_CAPS, MAX_PAGES>,
    ) -> Self {
        Self {
            schedule,
            space,
            procs,
        }
    }

    /// Secondary code-free constructor binding `schedule` and underlying [`PageSpace`] `raw_space`.
    #[must_use]
    pub const fn new(schedule: S, raw_space: P) -> Self {
        Self::from_parts(
            schedule,
            ProcessQuotaPageSpace::new(raw_space),
            ProcessSlotBank::new(),
        )
    }
}

impl<
        S: Schedule,
        P: PageSpace,
        const MAX_PROCS: usize,
        const MAX_CAPS: usize,
        const MAX_PAGES: usize,
    > ProcessTable<S, P, MAX_PROCS, MAX_CAPS, MAX_PAGES>
{
    fn reclaim_process_resources<H: Platform>(
        &mut self,
        domain: DomainId,
        platform: &mut H,
    ) -> Result<(), ProcessFault> {
        let mut removed = self.procs.remove(domain)?;
        while let Some(entry) = removed.mapped.pop_last() {
            platform
                .apply(KernelIntent::UnmapPage {
                    domain,
                    page: entry.vpage,
                })
                .map_err(ProcessFault::Platform)?;
        }
        let mut quiesced = QuiescedStreamSet::<8>::new();

        for raw_slot in 0..(MAX_CAPS.min(u16::MAX as usize) as u16) {
            let slot = CapSlot::new(raw_slot);
            if removed.caps.resolve(slot).is_ok() {
                let outcome = CapExchange::new(&mut self.space)
                    .revoke_and_release(DomainRealm::new(domain, &mut removed.caps), slot)
                    .map_err(ProcessFault::Capability)?;
                if let RevokeDisposition::PageReleased {
                    disposition: FrameDisposition::Quarantined { stream },
                    ..
                } = outcome
                {
                    if quiesced.should_emit(stream) {
                        platform
                            .apply(KernelIntent::QuiesceDma(stream))
                            .map_err(ProcessFault::Platform)?;
                    }
                }
            }
        }
        platform
            .apply(KernelIntent::RetireTask(domain))
            .map_err(ProcessFault::Platform)?;
        self.space
            .remove_quota(domain)
            .map_err(ProcessFault::Quota)?;
        Ok(())
    }

    fn terminate_and_switch<H: Platform>(
        &mut self,
        domain: DomainId,
        reason: ExitReason,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        if self.procs.slot_of(domain).is_none() {
            return Err(ProcessFault::Schedule(ScheduleFault::UnknownDomain));
        }
        self.reclaim_process_resources(domain, platform)?;
        let decision = self
            .schedule
            .transition_task(domain, TaskTransition::Terminate(reason))
            .map_err(ProcessFault::Schedule)?;
        decision.enact(platform).map_err(ProcessFault::Platform)?;
        Ok(decision)
    }
}

impl<
        S: Schedule,
        P: PageSpace,
        const MAX_PROCS: usize,
        const MAX_CAPS: usize,
        const MAX_PAGES: usize,
    > ProcessSpace for ProcessTable<S, P, MAX_PROCS, MAX_CAPS, MAX_PAGES>
{
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        let spec = blueprint.spec();
        let domain = spec.domain();
        if domain == DomainId::KERNEL {
            return Err(ProcessFault::Schedule(ScheduleFault::KernelDomainForbidden));
        }
        if self.procs.slot_of(domain).is_some() {
            return Err(ProcessFault::Schedule(ScheduleFault::DuplicateDomain));
        }
        if self.procs.count >= MAX_PROCS {
            return Err(ProcessFault::Schedule(ScheduleFault::TaskTableFull));
        }

        let slot_ceiling = MAX_CAPS.min(u16::MAX as usize) as u16;
        let record = ProcessRecord {
            domain,
            caps: SafeCapTable::new(
                blueprint.profile(),
                blueprint.cap_quota(),
                slot_ceiling,
                ArrayCapTable::new(),
            ),
            mapped: MappedPageSet::new(),
        };

        self.space
            .assign_quota(domain, spec.quota().ram())
            .map_err(ProcessFault::Quota)?;

        if let Err(plat_err) = platform.apply(KernelIntent::SpawnTask(spec.bootstrap())) {
            self.space
                .remove_quota(domain)
                .map_err(ProcessFault::Quota)?;
            return Err(ProcessFault::Platform(plat_err));
        }

        let decision = match self.schedule.admit(spec) {
            Ok(d) => d,
            Err(sched_err) => {
                platform
                    .apply(KernelIntent::RetireTask(domain))
                    .map_err(ProcessFault::Platform)?;
                self.space
                    .remove_quota(domain)
                    .map_err(ProcessFault::Quota)?;
                return Err(ProcessFault::Schedule(sched_err));
            }
        };

        self.procs
            .insert(record)
            .expect("pre-checked ProcessSlotBank capacity");
        decision.enact(platform).map_err(ProcessFault::Platform)?;
        Ok(decision)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        let proc_rec = self
            .procs
            .get_mut(domain)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;

        match op {
            ProcessMemoryOp::AllocateAndMap { vpage, access } => {
                if !proc_rec.mapped.has_vpage(vpage) && proc_rec.mapped.len >= MAX_PAGES {
                    return Err(ProcessFault::MappingLimitReached);
                }
                let allocated = CapExchange::new(&mut self.space)
                    .allocate_page(DomainRealm::new(domain, &mut proc_rec.caps))
                    .map_err(ProcessFault::Capability)?;

                if let Err(cap_err) = DomainCapPortal::new(domain, &proc_rec.caps, platform)
                    .map_page_slot(allocated.slot(), vpage, access)
                {
                    CapExchange::new(&mut self.space)
                        .revoke_and_release(
                            DomainRealm::new(domain, &mut proc_rec.caps),
                            allocated.slot(),
                        )
                        .map_err(ProcessFault::Capability)?;
                    return Err(ProcessFault::Capability(cap_err));
                }
                proc_rec
                    .mapped
                    .upsert(MappedPageEntry::new(vpage, allocated.frame(), access))
                    .expect("pre-checked mapping capacity");
                Ok(ProcessMemoryOutcome::Allocated(allocated))
            }
            ProcessMemoryOp::MapSlot {
                slot,
                vpage,
                access,
            } => {
                if !proc_rec.mapped.has_vpage(vpage) && proc_rec.mapped.len >= MAX_PAGES {
                    return Err(ProcessFault::MappingLimitReached);
                }
                let Capability::Page(page_cap) = proc_rec
                    .caps
                    .resolve(slot)
                    .map_err(ProcessFault::Capability)?
                else {
                    return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
                };
                DomainCapPortal::new(domain, &proc_rec.caps, platform)
                    .map_page_slot(slot, vpage, access)
                    .map_err(ProcessFault::Capability)?;
                proc_rec
                    .mapped
                    .upsert(MappedPageEntry::new(vpage, page_cap.frame(), access))?;
                Ok(ProcessMemoryOutcome::Mapped(page_cap.frame()))
            }
            ProcessMemoryOp::FreezeAndRemap {
                slot,
                vpage,
                access,
            } => {
                if !proc_rec.mapped.has_vpage(vpage) && proc_rec.mapped.len >= MAX_PAGES {
                    return Err(ProcessFault::MappingLimitReached);
                }
                let Capability::Page(page_cap) = proc_rec
                    .caps
                    .resolve(slot)
                    .map_err(ProcessFault::Capability)?
                else {
                    return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
                };

                if page_cap.rights() == PageRights::Exclusive {
                    self.space
                        .transition(
                            page_cap.frame(),
                            OwnershipTransition::Freeze { owner: domain },
                        )
                        .map_err(ProcessFault::Memory)?;
                    proc_rec
                        .caps
                        .freeze_slot(slot)
                        .map_err(ProcessFault::Capability)?;
                }

                DomainCapPortal::new(domain, &proc_rec.caps, platform)
                    .map_page_slot(slot, vpage, access)
                    .map_err(ProcessFault::Capability)?;
                proc_rec
                    .mapped
                    .upsert(MappedPageEntry::new(vpage, page_cap.frame(), access))?;
                Ok(ProcessMemoryOutcome::Frozen(page_cap.frame()))
            }
            ProcessMemoryOp::MapMmio {
                slot,
                frame_offset,
                vpage,
            } => {
                if !proc_rec.mapped.has_vpage(vpage) && proc_rec.mapped.len >= MAX_PAGES {
                    return Err(ProcessFault::MappingLimitReached);
                }
                let frame = proc_rec
                    .caps
                    .resolve(slot)
                    .map_err(ProcessFault::Capability)?
                    .authorize_mmio_map(frame_offset)
                    .map_err(ProcessFault::Capability)?;
                DomainCapPortal::new(domain, &proc_rec.caps, platform)
                    .map_mmio_slot(slot, frame_offset, vpage)
                    .map_err(ProcessFault::Capability)?;
                proc_rec.mapped.upsert(MappedPageEntry::new(
                    vpage,
                    frame,
                    PageAccess::DeviceMmio,
                ))?;
                Ok(ProcessMemoryOutcome::Mapped(frame))
            }
            ProcessMemoryOp::Unmap { vpage } => {
                if !proc_rec.mapped.remove_vpage(vpage) {
                    return Err(ProcessFault::Platform(PlatformFault::NotMapped));
                }
                platform
                    .apply(KernelIntent::UnmapPage {
                        domain,
                        page: vpage,
                    })
                    .map_err(ProcessFault::Platform)?;
                Ok(ProcessMemoryOutcome::Unmapped)
            }
        }
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        match op {
            ProcessCapOp::Grant { domain, cap } => {
                if matches!(cap, Capability::Page(_)) {
                    return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
                }
                let proc_rec = self
                    .procs
                    .get_mut(domain)
                    .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
                let slot = proc_rec.caps.grant(cap).map_err(ProcessFault::Capability)?;
                Ok(ProcessCapOutcome::Granted(slot))
            }
            ProcessCapOp::AuthorizeChannel {
                domain,
                channel_slot,
                required,
                transfer,
            } => {
                let proc_rec = self
                    .procs
                    .get_mut(domain)
                    .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
                let Capability::Channel(ch) = proc_rec
                    .caps
                    .resolve(channel_slot)
                    .map_err(ProcessFault::Capability)?
                else {
                    return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
                };
                ch.verify_rights(required)
                    .map_err(ProcessFault::Capability)?;
                match transfer {
                    CapTransfer::None => {}
                    CapTransfer::Move(src_slot) => {
                        let _ = proc_rec
                            .caps
                            .resolve(src_slot)
                            .map_err(ProcessFault::Capability)?;
                    }
                    CapTransfer::Freeze(src_slot) => {
                        let cap = proc_rec
                            .caps
                            .resolve(src_slot)
                            .map_err(ProcessFault::Capability)?;
                        if !matches!(cap, Capability::Page(_)) {
                            return Err(ProcessFault::Capability(CapFault::FreezeUnsupported));
                        }
                    }
                }
                Ok(ProcessCapOutcome::AuthorizedChannel(ch))
            }
            ProcessCapOp::AuthorizeIrq { domain, irq_slot } => {
                let proc_rec = self
                    .procs
                    .get_mut(domain)
                    .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
                let line = proc_rec
                    .caps
                    .resolve(irq_slot)
                    .map_err(ProcessFault::Capability)?
                    .authorize_irq()
                    .map_err(ProcessFault::Capability)?;
                Ok(ProcessCapOutcome::AuthorizedIrq(line))
            }
            ProcessCapOp::AuthorizeDma { domain, dma_slot } => {
                let proc_rec = self
                    .procs
                    .get_mut(domain)
                    .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
                let dma = proc_rec
                    .caps
                    .resolve(dma_slot)
                    .map_err(ProcessFault::Capability)?
                    .authorize_dma()
                    .map_err(ProcessFault::Capability)?;
                Ok(ProcessCapOutcome::AuthorizedDma(dma))
            }
            ProcessCapOp::Transfer {
                from,
                to,
                directive,
            } => {
                let pair = self.procs.pair_mut(from, to)?;
                let inspected = match directive {
                    CapTransfer::None => None,
                    CapTransfer::Move(slot) | CapTransfer::Freeze(slot) => Some(
                        pair.from
                            .caps
                            .resolve(slot)
                            .map_err(ProcessFault::Capability)?,
                    ),
                };
                let outcome = CapExchange::new(&mut self.space)
                    .transfer(
                        DomainRealm::new(from, &mut pair.from.caps),
                        DomainRealm::new(to, &mut pair.to.caps),
                        directive,
                    )
                    .map_err(ProcessFault::Capability)?;

                if let Some(Capability::Page(page_cap)) = inspected {
                    match directive {
                        CapTransfer::Move(_) => {
                            if !pair.from.retains_frame(page_cap.frame()) {
                                pair.from.mapped.unmap_frame_on(
                                    from,
                                    page_cap.frame(),
                                    platform,
                                )?;
                            }
                        }
                        CapTransfer::Freeze(_) if page_cap.rights() == PageRights::Exclusive => {
                            pair.from.mapped.downgrade_writable_frame_on(
                                from,
                                page_cap.frame(),
                                platform,
                            )?;
                        }
                        CapTransfer::Freeze(_) | CapTransfer::None => {}
                    }
                }

                Ok(ProcessCapOutcome::Transferred(outcome))
            }
        }
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        match step {
            ProcessStep::Tick { delta_ns } => {
                let decision = self.schedule.on_tick(delta_ns);
                decision.enact(platform).map_err(ProcessFault::Platform)?;
                Ok(AdvanceOutcome::Scheduled(decision))
            }
            ProcessStep::Transition {
                domain,
                action: TaskTransition::Terminate(reason),
            } => {
                let decision = self.terminate_and_switch(domain, reason, platform)?;
                Ok(AdvanceOutcome::Scheduled(decision))
            }
            ProcessStep::Transition { domain, action } => {
                let decision = self
                    .schedule
                    .transition_task(domain, action)
                    .map_err(ProcessFault::Schedule)?;
                decision.enact(platform).map_err(ProcessFault::Platform)?;
                Ok(AdvanceOutcome::Scheduled(decision))
            }
            ProcessStep::ImbueReply { domain, payload } => {
                if self.procs.slot_of(domain).is_none() {
                    return Err(ProcessFault::Schedule(ScheduleFault::UnknownDomain));
                }
                platform
                    .apply(KernelIntent::ImbueRegisters { domain, payload })
                    .map_err(ProcessFault::Platform)?;
                Ok(AdvanceOutcome::Imbued)
            }
            ProcessStep::ContainFault(fault) => {
                let Some(outcome) = self.schedule.fault_active(fault.kind()) else {
                    return Ok(AdvanceOutcome::IdleFaultIgnored);
                };
                self.reclaim_process_resources(outcome.culprit(), platform)?;
                outcome
                    .decision()
                    .enact(platform)
                    .map_err(ProcessFault::Platform)?;
                Ok(AdvanceOutcome::FaultContained(outcome))
            }
        }
    }
}

impl<
        S: Schedule,
        P: PageSpace + DmaFrameGuard,
        const MAX_PROCS: usize,
        const MAX_CAPS: usize,
        const MAX_PAGES: usize,
    > ProcessDma for ProcessTable<S, P, MAX_PROCS, MAX_CAPS, MAX_PAGES>
{
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        let proc_rec = self
            .procs
            .get_mut(domain)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        let dma_cap = proc_rec
            .caps
            .resolve(dma_slot)
            .map_err(ProcessFault::Capability)?
            .authorize_dma()
            .map_err(ProcessFault::Capability)?;
        let Capability::Page(page_cap) = proc_rec
            .caps
            .resolve(page_slot)
            .map_err(ProcessFault::Capability)?
        else {
            return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
        };
        if page_cap.rights() != PageRights::Exclusive {
            return Err(ProcessFault::Capability(CapFault::InsufficientRights));
        }
        self.space
            .pin_dma(
                DmaPin::new(domain, dma_cap.stream(), page_cap.frame()),
                dma_cap.ceiling_pages(),
            )
            .map_err(ProcessFault::Quarantine)?;
        Ok(page_cap.frame())
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        let proc_rec = self
            .procs
            .get_mut(domain)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        let dma_cap = proc_rec
            .caps
            .resolve(dma_slot)
            .map_err(ProcessFault::Capability)?
            .authorize_dma()
            .map_err(ProcessFault::Capability)?;
        let Capability::Page(page_cap) = proc_rec
            .caps
            .resolve(page_slot)
            .map_err(ProcessFault::Capability)?
        else {
            return Err(ProcessFault::Capability(CapFault::WrongCapabilityKind));
        };
        self.space
            .unpin_dma(DmaPin::new(domain, dma_cap.stream(), page_cap.frame()))
            .map_err(ProcessFault::Quarantine)?;
        Ok(page_cap.frame())
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.space
            .reclaim_quarantined_stream(proof)
            .map_err(ProcessFault::Quarantine)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        let proc_rec = self
            .procs
            .get_mut(domain)
            .ok_or(ProcessFault::Schedule(ScheduleFault::UnknownDomain))?;
        let dma_cap = proc_rec
            .caps
            .resolve(dma_slot)
            .map_err(ProcessFault::Capability)?
            .authorize_dma()
            .map_err(ProcessFault::Capability)?;
        let rebound = self
            .space
            .rebind_quarantined_stream(dma_cap.stream(), domain, dma_cap.ceiling_pages())
            .map_err(ProcessFault::Quarantine)?;

        let mut granted_slots = [CapSlot::new(0); crate::quarantine::MAX_QUARANTINED_BATCH];
        let mut granted_len = 0usize;
        for &frame in rebound.frames() {
            match proc_rec
                .caps
                .grant(Capability::Page(PageCap::exclusive(frame)))
            {
                Ok(slot) => {
                    granted_slots[granted_len] = slot;
                    granted_len += 1;
                }
                Err(cap_err) => {
                    for &slot in &granted_slots[..granted_len] {
                        let _ = proc_rec.caps.revoke(slot);
                    }
                    for &rebound_frame in rebound.frames() {
                        let _ = self.space.release_frame(rebound_frame, domain);
                    }
                    return Err(ProcessFault::Capability(cap_err));
                }
            }
        }
        Ok(rebound)
    }
}

/// [`ProcessSpace`] decorator enforcing `[1, max_domains)` user-domain bounds across all operations.
pub struct BoundedProcessSpace<R> {
    max_domains: u16,
    origin: R,
}

impl<R> BoundedProcessSpace<R> {
    /// Code-free constructor capping valid user domain identifiers strictly below `max_domains`.
    #[must_use]
    pub const fn new(max_domains: u16, origin: R) -> Self {
        Self {
            max_domains,
            origin,
        }
    }

    const fn verify_user_domain(&self, domain: DomainId) -> Result<(), ProcessFault> {
        if domain.raw() == DomainId::KERNEL.raw() {
            Err(ProcessFault::Schedule(ScheduleFault::KernelDomainForbidden))
        } else if domain.raw() >= self.max_domains {
            Err(ProcessFault::Schedule(ScheduleFault::InvalidDomain))
        } else {
            Ok(())
        }
    }
}

impl<R: ProcessSpace> ProcessSpace for BoundedProcessSpace<R> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        self.verify_user_domain(blueprint.domain())?;
        self.origin.spawn(blueprint, platform)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.verify_user_domain(domain)?;
        self.origin.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        match op {
            ProcessCapOp::Grant { domain, .. }
            | ProcessCapOp::AuthorizeChannel { domain, .. }
            | ProcessCapOp::AuthorizeIrq { domain, .. }
            | ProcessCapOp::AuthorizeDma { domain, .. } => {
                self.verify_user_domain(domain)?;
            }
            ProcessCapOp::Transfer { from, to, .. } => {
                self.verify_user_domain(from)?;
                self.verify_user_domain(to)?;
            }
        }
        self.origin.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        match step {
            ProcessStep::Transition { domain, .. } | ProcessStep::ImbueReply { domain, .. } => {
                self.verify_user_domain(domain)?;
            }
            ProcessStep::Tick { .. } | ProcessStep::ContainFault(_) => {}
        }
        self.origin.advance(step, platform)
    }
}

/// [`ProcessSpace`] decorator enforcing a dynamic concurrency ceiling `max_procs` on live processes.
pub struct CappedProcessSpace<R> {
    max_procs: u16,
    live_procs: u16,
    origin: R,
}

impl<R> CappedProcessSpace<R> {
    const fn with_live(max_procs: u16, live_procs: u16, origin: R) -> Self {
        Self {
            max_procs,
            live_procs,
            origin,
        }
    }

    /// Secondary code-free constructor capping concurrent processes in `origin` to `max_procs`.
    #[must_use]
    pub const fn new(max_procs: u16, origin: R) -> Self {
        Self::with_live(max_procs, 0, origin)
    }
}

impl<R: ProcessSpace> ProcessSpace for CappedProcessSpace<R> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        if self.live_procs >= self.max_procs {
            return Err(ProcessFault::Schedule(ScheduleFault::TaskTableFull));
        }
        let decision = self.origin.spawn(blueprint, platform)?;
        self.live_procs += 1;
        Ok(decision)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.origin.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.origin.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        let is_terminate = matches!(
            step,
            ProcessStep::Transition {
                action: TaskTransition::Terminate(_),
                ..
            }
        );
        let outcome = self.origin.advance(step, platform)?;
        if is_terminate || matches!(outcome, AdvanceOutcome::FaultContained(_)) {
            self.live_procs = self.live_procs.saturating_sub(1);
        }
        Ok(outcome)
    }
}

/// Structural [`ProcessSpace`] decorator locking down post-boot [`ProcessSpace::spawn`] calls
/// (`Err(ProcessFault::SpaceSealed)`) once static services and drivers have been launched.
pub struct SealedProcessSpace<R> {
    origin: R,
}

impl<R> SealedProcessSpace<R> {
    /// Code-free constructor sealing `origin` against new process spawns.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: ProcessSpace> ProcessSpace for SealedProcessSpace<R> {
    fn spawn<H: Platform>(
        &mut self,
        _blueprint: ProcessBlueprint,
        _platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        Err(ProcessFault::SpaceSealed)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.origin.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.origin.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        self.origin.advance(step, platform)
    }
}

/// [`ProcessSpace`] decorator tallying successful [`ProcessSpace::spawn`] admissions into `spawns`.
pub struct CountedProcessSpace<'a, R> {
    spawns: &'a mut usize,
    origin: R,
}

impl<'a, R> CountedProcessSpace<'a, R> {
    /// Code-free constructor incrementing `spawns` on each successful process admission.
    #[must_use]
    pub const fn new(spawns: &'a mut usize, origin: R) -> Self {
        Self { spawns, origin }
    }
}

impl<R: ProcessSpace> ProcessSpace for CountedProcessSpace<'_, R> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        let decision = self.origin.spawn(blueprint, platform)?;
        *self.spawns = self.spawns.saturating_add(1);
        Ok(decision)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.origin.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.origin.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        self.origin.advance(step, platform)
    }
}

/// Diagnostic [`ProcessSpace`] decorator logging process lifecycle, memory, and capability events onto `console`.
pub struct TracedProcessSpace<R, C> {
    origin: R,
    console: C,
}

impl<R, C> TracedProcessSpace<R, C> {
    /// Code-free constructor wrapping `origin` with `[PROC ]` diagnostics onto `console`.
    #[must_use]
    pub const fn new(origin: R, console: C) -> Self {
        Self { origin, console }
    }
}

impl<R: ProcessSpace, C: Console> ProcessSpace for TracedProcessSpace<R, C> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        let outcome = self.origin.spawn(blueprint, platform);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
            .inscribe_line(format_args!("spawn({blueprint}) -> {outcome:?}"));
        outcome
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        let outcome = self.origin.apply_memory(domain, op, platform);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] ")).inscribe_line(format_args!(
            "memory(dom={}, {op}) -> {outcome:?}",
            domain.raw()
        ));
        outcome
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        let outcome = self.origin.apply_capability(op, platform);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
            .inscribe_line(format_args!("cap({op}) -> {outcome:?}"));
        outcome
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        let outcome = self.origin.advance(step, platform);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
            .inscribe_line(format_args!("advance({step}) -> {outcome:?}"));
        outcome
    }
}

/// [`ProcessSpace`] decorator enforcing strict `W^X` page-lifecycle transitions on [`ProcessMemoryOp`]:
/// `AllocateAndMap` may only map `Exclusive` RAM (`ReadWrite` or `ReadOnly`), and `FreezeAndRemap`
/// may only remap `Frozen` RAM (`ReadExecute` or `ReadOnly`).
pub struct WxLifecycleProcessSpace<R> {
    origin: R,
}

impl<R> WxLifecycleProcessSpace<R> {
    /// Code-free constructor wrapping `origin` with `W^X` `ProcessMemoryOp` enforcement.
    #[must_use]
    pub const fn new(origin: R) -> Self {
        Self { origin }
    }
}

impl<R: ProcessSpace> ProcessSpace for WxLifecycleProcessSpace<R> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        self.origin.spawn(blueprint, platform)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        op.validate_wx_lifecycle()?;
        self.origin.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.origin.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        self.origin.advance(step, platform)
    }
}

/// Envelope composing [`BoundedProcessSpace`], [`CappedProcessSpace`], and
/// [`WxLifecycleProcessSpace`] around any [`ProcessSpace`].
pub struct SafeProcessSpace<R> {
    inner: BoundedProcessSpace<CappedProcessSpace<WxLifecycleProcessSpace<R>>>,
}

impl<R> SafeProcessSpace<R> {
    const fn from_inner(
        inner: BoundedProcessSpace<CappedProcessSpace<WxLifecycleProcessSpace<R>>>,
    ) -> Self {
        Self { inner }
    }

    /// Secondary code-free constructor guarding `raw` with `max_domains`, `max_procs`, and `W^X` lifecycle rules.
    #[must_use]
    pub const fn new(max_domains: u16, max_procs: u16, raw: R) -> Self {
        Self::from_inner(BoundedProcessSpace::new(
            max_domains,
            CappedProcessSpace::new(max_procs, WxLifecycleProcessSpace::new(raw)),
        ))
    }
}

impl<R: ProcessSpace> ProcessSpace for SafeProcessSpace<R> {
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        self.inner.spawn(blueprint, platform)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.inner.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.inner.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        self.inner.advance(step, platform)
    }
}

impl<R: ProcessDma> ProcessDma for BoundedProcessSpace<R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.verify_user_domain(domain)?;
        self.origin.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.verify_user_domain(domain)?;
        self.origin.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.verify_user_domain(domain)?;
        self.origin.rebind_dma_stream(domain, dma_slot)
    }
}

impl<R: ProcessDma> ProcessDma for CappedProcessSpace<R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.rebind_dma_stream(domain, dma_slot)
    }
}

impl<R: ProcessDma> ProcessDma for WxLifecycleProcessSpace<R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.rebind_dma_stream(domain, dma_slot)
    }
}

impl<R: ProcessDma> ProcessDma for SealedProcessSpace<R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.rebind_dma_stream(domain, dma_slot)
    }
}

impl<R: ProcessDma> ProcessDma for CountedProcessSpace<'_, R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.origin.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.origin.rebind_dma_stream(domain, dma_slot)
    }
}

impl<R: ProcessDma, C: Console> ProcessDma for TracedProcessSpace<R, C> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        let outcome = self.origin.pin_dma_page(domain, dma_slot, page_slot);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] ")).inscribe_line(format_args!(
            "pin_dma(dom={}, dma={}, page={}) -> {outcome:?}",
            domain.raw(),
            dma_slot.index(),
            page_slot.index()
        ));
        outcome
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        let outcome = self.origin.unpin_dma_page(domain, dma_slot, page_slot);
        Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] ")).inscribe_line(format_args!(
            "unpin_dma(dom={}, dma={}, page={}) -> {outcome:?}",
            domain.raw(),
            dma_slot.index(),
            page_slot.index()
        ));
        outcome
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        let outcome = self.origin.reclaim_dma_stream(proof);
        match &outcome {
            Ok(frames) => {
                Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] ")).inscribe_line(
                    format_args!("reclaim_dma({proof}) -> Ok({} frames)", frames.len()),
                )
            }
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
                .inscribe_line(format_args!("reclaim_dma({proof}) -> Err({fault:?})")),
        }
        outcome
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        let outcome = self.origin.rebind_dma_stream(domain, dma_slot);
        match &outcome {
            Ok(frames) => Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
                .inscribe_line(format_args!(
                    "rebind_dma(dom={}, dma={}) -> Ok({} frames)",
                    domain.raw(),
                    dma_slot.index(),
                    frames.len()
                )),
            Err(fault) => Scribe::new(TaggedConsole::new(&mut self.console, "[PROC ] "))
                .inscribe_line(format_args!(
                    "rebind_dma(dom={}, dma={}) -> Err({fault:?})",
                    domain.raw(),
                    dma_slot.index()
                )),
        }
        outcome
    }
}

impl<R: ProcessDma> ProcessDma for SafeProcessSpace<R> {
    fn pin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.inner.pin_dma_page(domain, dma_slot, page_slot)
    }

    fn unpin_dma_page(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
        page_slot: CapSlot,
    ) -> Result<FrameAddress, ProcessFault> {
        self.inner.unpin_dma_page(domain, dma_slot, page_slot)
    }

    fn reclaim_dma_stream(
        &mut self,
        proof: StreamResetProof,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.inner.reclaim_dma_stream(proof)
    }

    fn rebind_dma_stream(
        &mut self,
        domain: DomainId,
        dma_slot: CapSlot,
    ) -> Result<QuarantinedFrames, ProcessFault> {
        self.inner.rebind_dma_stream(domain, dma_slot)
    }
}

/// First-class deterministic `no_std` fake [`ProcessSpace`] (`FakeProcessSpace`) with built-in
/// [`ContiguousFramePool`] and [`RoundRobinSchedule`] for isolated unit testing.
pub struct FakeProcessSpace<
    const MAX_PROCS: usize,
    const MAX_CAPS: usize,
    const MAX_FRAMES: usize = 16,
> {
    inner: ProcessTable<
        RoundRobinSchedule<MAX_PROCS>,
        OwnedPageSpace<ContiguousFramePool<1>, MAX_FRAMES>,
        MAX_PROCS,
        MAX_CAPS,
    >,
}

impl<const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_FRAMES: usize>
    FakeProcessSpace<MAX_PROCS, MAX_CAPS, MAX_FRAMES>
{
    const fn from_inner(
        inner: ProcessTable<
            RoundRobinSchedule<MAX_PROCS>,
            OwnedPageSpace<ContiguousFramePool<1>, MAX_FRAMES>,
            MAX_PROCS,
            MAX_CAPS,
        >,
    ) -> Self {
        Self { inner }
    }

    /// Secondary code-free `const fn` constructor seeding all frames in `span`.
    #[must_use]
    pub const fn new(span: FrameSpan) -> Self {
        Self::from_inner(ProcessTable::new(
            RoundRobinSchedule::new(),
            OwnedPageSpace::new(ContiguousFramePool::new(span)),
        ))
    }
}

impl<const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_FRAMES: usize> Default
    for FakeProcessSpace<MAX_PROCS, MAX_CAPS, MAX_FRAMES>
{
    fn default() -> Self {
        Self::new(FrameSpan::new(
            FrameAddress::from_frame_index(0x50000),
            MAX_FRAMES,
        ))
    }
}

impl<const MAX_PROCS: usize, const MAX_CAPS: usize, const MAX_FRAMES: usize> ProcessSpace
    for FakeProcessSpace<MAX_PROCS, MAX_CAPS, MAX_FRAMES>
{
    fn spawn<H: Platform>(
        &mut self,
        blueprint: ProcessBlueprint,
        platform: &mut H,
    ) -> Result<ScheduleDecision, ProcessFault> {
        self.inner.spawn(blueprint, platform)
    }

    fn apply_memory<H: Platform>(
        &mut self,
        domain: DomainId,
        op: ProcessMemoryOp,
        platform: &mut H,
    ) -> Result<ProcessMemoryOutcome, ProcessFault> {
        self.inner.apply_memory(domain, op, platform)
    }

    fn apply_capability<H: Platform>(
        &mut self,
        op: ProcessCapOp,
        platform: &mut H,
    ) -> Result<ProcessCapOutcome, ProcessFault> {
        self.inner.apply_capability(op, platform)
    }

    fn advance<H: Platform>(
        &mut self,
        step: ProcessStep,
        platform: &mut H,
    ) -> Result<AdvanceOutcome, ProcessFault> {
        self.inner.advance(step, platform)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
    use crate::captable::{TimerCap, TimerRights};
    use crate::console::FakeConsole;
    use crate::context::TaskBootstrap;
    use crate::event::{AccessAttempt, FaultKind};
    use crate::frame::{FakeFramePool, FrameFault};
    use crate::platform::FakePlatform;
    use crate::quota::{CpuQuota, ProcessQuota, RamQuota};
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
    fn safe_sealed_counted_and_traced_process_space_decorators_enforce_quotas_and_reclaim_frames() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<4, 32>::new("aarch64", "EL1", caps);
        let span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 6);
        let mut pool = FakeFramePool::<6>::new();
        pool.seed_span(span);

        let mut log = FakeConsole::<2048>::new();
        let mut spawns = 0;

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);

        {
            let mut space = SafeProcessSpace::new(
                8,
                2,
                CountedProcessSpace::new(
                    &mut spawns,
                    TracedProcessSpace::new(
                        ProcessTable::<_, _, 4, 8>::new(
                            RoundRobinSchedule::<4>::new(),
                            OwnedPageSpace::<_, 6>::new(&mut pool),
                        ),
                        &mut log,
                    ),
                ),
            );

            // Out-of-bounds domain (8 >= 8) rejected by BoundedProcessSpace:
            assert_eq!(
                space.spawn(
                    sample_blueprint(8, SandboxProfile::APPLICATION, 2),
                    &mut platform
                ),
                Err(ProcessFault::Schedule(ScheduleFault::InvalidDomain))
            );

            space
                .spawn(
                    sample_blueprint(1, SandboxProfile::PURE_COMPUTATION, 2),
                    &mut platform,
                )
                .unwrap();

            // PURE_COMPUTATION forbids TimerCap:
            let ten_ms = TimerQuantum::from_millis(10).unwrap();
            assert_eq!(
                space.apply_capability(
                    ProcessCapOp::Grant {
                        domain: dom1,
                        cap: Capability::Timer(TimerCap::new(TimerRights::ReadClock, ten_ms)),
                    },
                    &mut platform,
                ),
                Err(ProcessFault::Capability(CapFault::KindForbidden))
            );

            let code_vpage = VirtualPage::from_aligned(0x0040_0000).unwrap();
            let stack_vpage = VirtualPage::from_aligned(0x0040_1000).unwrap();
            let extra_vpage = VirtualPage::from_aligned(0x0040_2000).unwrap();

            // WxLifecycleProcessSpace blocks AllocateAndMap directly into ReadExecute:
            assert_eq!(
                space.apply_memory(
                    dom1,
                    ProcessMemoryOp::AllocateAndMap {
                        vpage: code_vpage,
                        access: PageAccess::ReadExecute,
                    },
                    &mut platform,
                ),
                Err(ProcessFault::Capability(CapFault::InsufficientRights))
            );

            let ProcessMemoryOutcome::Allocated(code_alloc) = space
                .apply_memory(
                    dom1,
                    ProcessMemoryOp::AllocateAndMap {
                        vpage: code_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    &mut platform,
                )
                .unwrap()
            else {
                panic!("expected Allocated outcome");
            };

            // WxLifecycleProcessSpace blocks FreezeAndRemap with writable ReadWrite:
            assert_eq!(
                space.apply_memory(
                    dom1,
                    ProcessMemoryOp::FreezeAndRemap {
                        slot: code_alloc.slot(),
                        vpage: code_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    &mut platform,
                ),
                Err(ProcessFault::Capability(CapFault::InsufficientRights))
            );
            space
                .apply_memory(
                    dom1,
                    ProcessMemoryOp::AllocateAndMap {
                        vpage: stack_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    &mut platform,
                )
                .unwrap();

            // 3rd Exclusive page exceeds dom1's 2-page RamQuota:
            assert_eq!(
                space.apply_memory(
                    dom1,
                    ProcessMemoryOp::AllocateAndMap {
                        vpage: extra_vpage,
                        access: PageAccess::ReadWrite,
                    },
                    &mut platform,
                ),
                Err(ProcessFault::Capability(CapFault::Memory(
                    MemoryFault::Pool(FrameFault::QuotaExceeded)
                )))
            );

            // Freeze code page into ReadExecute (credits 1 Exclusive page back to dom1):
            assert!(matches!(
                space.apply_memory(
                    dom1,
                    ProcessMemoryOp::FreezeAndRemap {
                        slot: code_alloc.slot(),
                        vpage: code_vpage,
                        access: PageAccess::ReadExecute,
                    },
                    &mut platform,
                ),
                Ok(ProcessMemoryOutcome::Frozen(_))
            ));

            // Spawn dom2 (reaches CappedProcessSpace limit of 2):
            space
                .spawn(
                    sample_blueprint(2, SandboxProfile::APPLICATION, 2),
                    &mut platform,
                )
                .unwrap();
            assert_eq!(
                space.spawn(
                    sample_blueprint(3, SandboxProfile::APPLICATION, 2),
                    &mut platform
                ),
                Err(ProcessFault::Schedule(ScheduleFault::TaskTableFull))
            );

            // Share dom1's Frozen code page into dom2:
            assert!(matches!(
                space.apply_capability(
                    ProcessCapOp::Transfer {
                        from: dom1,
                        to: dom2,
                        directive: CapTransfer::Freeze(code_alloc.slot()),
                    },
                    &mut platform,
                ),
                Ok(ProcessCapOutcome::Transferred(
                    TransferOutcome::Delivered { .. }
                ))
            ));

            // Faulting active dom1 reclaims dom1's stack page, retains shared Frozen code page,
            // decrements CappedProcessSpace live count, and switches to dom2:
            let fault = PageFaultRecord::new(
                0x0040_0008,
                AccessAttempt::InstructionFetch,
                FaultKind::PrivilegeViolation,
            );
            assert_eq!(
                space.advance(ProcessStep::ContainFault(fault), &mut platform),
                Ok(AdvanceOutcome::FaultContained(FaultOutcome::new(
                    dom1,
                    ScheduleDecision::SwitchTo(dom2),
                )))
            );

            // SealedProcessSpace blocks new spawns while allowing dom2 to terminate cleanly:
            let mut sealed = SealedProcessSpace::new(&mut space);
            assert_eq!(
                sealed.spawn(
                    sample_blueprint(3, SandboxProfile::APPLICATION, 2),
                    &mut platform
                ),
                Err(ProcessFault::SpaceSealed)
            );
            assert_eq!(
                sealed.advance(
                    ProcessStep::Transition {
                        domain: dom2,
                        action: TaskTransition::Terminate(ExitReason::Normal(0)),
                    },
                    &mut platform,
                ),
                Ok(AdvanceOutcome::Scheduled(ScheduleDecision::SwitchTo(
                    DomainId::KERNEL
                )))
            );
        }

        assert_eq!(spawns, 2);
        assert_eq!(pool.available(), 6);
        assert!(log.text().unwrap().contains("[PROC ] spawn("));
    }

    #[test]
    fn fk_process_space_drives_deterministic_lifecycle() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut platform = FakePlatform::<2, 16>::new("sim64", "EL1", caps);
        let span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 4);
        let mut fk = FakeProcessSpace::<4, 4, 4>::new(span);
        let _default_fk = FakeProcessSpace::<2, 4, 2>::default();

        assert_eq!(
            fk.spawn(
                sample_blueprint(1, SandboxProfile::APPLICATION, 2),
                &mut platform
            ),
            Ok(ScheduleDecision::SwitchTo(DomainId::new(1)))
        );
    }

    #[test]
    fn cross_process_page_move_unmaps_sender_and_freeze_downgrades_writable_pte() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let raw_plat = FakePlatform::<4, 32>::new("aarch64", "EL1", caps);
        let mut platform = crate::platform::CheckedMmuPlatform::<_, 16>::new(raw_plat);
        let span = FrameSpan::new(FrameAddress::from_aligned(0x6000_0000).unwrap(), 4);
        let mut space = SafeProcessSpace::new(8, 4, FakeProcessSpace::<4, 8, 4>::new(span));

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        space
            .spawn(
                sample_blueprint(1, SandboxProfile::APPLICATION, 2),
                &mut platform,
            )
            .unwrap();
        space
            .spawn(
                sample_blueprint(2, SandboxProfile::APPLICATION, 2),
                &mut platform,
            )
            .unwrap();

        let vpage_a = VirtualPage::from_aligned(0x0080_0000).unwrap();
        let vpage_b = VirtualPage::from_aligned(0x0080_1000).unwrap();

        // 1. Move of Exclusive page automatically unmaps dom1's ReadWrite mapping so dom2 can map ReadWrite:
        let ProcessMemoryOutcome::Allocated(move_alloc) = space
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: vpage_a,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessCapOutcome::Transferred(TransferOutcome::Delivered {
            receiver_slot: dom2_moved_slot,
        }) = space
            .apply_capability(
                ProcessCapOp::Transfer {
                    from: dom1,
                    to: dom2,
                    directive: CapTransfer::Move(move_alloc.slot()),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Delivered");
        };
        assert_eq!(
            space.apply_memory(
                dom2,
                ProcessMemoryOp::MapSlot {
                    slot: dom2_moved_slot,
                    vpage: vpage_a,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            ),
            Ok(ProcessMemoryOutcome::Mapped(move_alloc.frame()))
        );

        // 2. Freeze of Exclusive ReadWrite page automatically downgrades dom1 to ReadOnly so dom2 maps ReadOnly:
        let ProcessMemoryOutcome::Allocated(freeze_alloc) = space
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: vpage_b,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessCapOutcome::Transferred(TransferOutcome::Delivered {
            receiver_slot: dom2_frozen_slot,
        }) = space
            .apply_capability(
                ProcessCapOp::Transfer {
                    from: dom1,
                    to: dom2,
                    directive: CapTransfer::Freeze(freeze_alloc.slot()),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Delivered");
        };
        assert_eq!(
            space.apply_memory(
                dom2,
                ProcessMemoryOp::MapSlot {
                    slot: dom2_frozen_slot,
                    vpage: vpage_b,
                    access: PageAccess::ReadOnly,
                },
                &mut platform,
            ),
            Ok(ProcessMemoryOutcome::Mapped(freeze_alloc.frame()))
        );
    }

    #[test]
    fn process_table_deduplicates_quiesce_dma_and_rolls_back_failed_stream_rebind_atomically() {
        use core::num::{NonZeroU16, NonZeroU64};

        use crate::captable::DmaCap;
        use crate::quarantine::{DmaGuardedPageSpace, SafeDmaQuarantine, TableDmaQuarantine};

        let span = FrameSpan::new(FrameAddress::from_aligned(0x8800_0000).unwrap(), 2);
        let mut pool = FakeFramePool::<2>::new();
        pool.seed_span(span);

        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 4>::new(&mut pool),
            SafeDmaQuarantine::new(4, 4, TableDmaQuarantine::<4, 4>::new()),
        );
        let mut space = SafeProcessSpace::new(
            8,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let mut platform = FakePlatform::<4, 64>::new(
            "aarch64",
            "EL1",
            HardwareCapabilities::new(
                AsidSupport::Hardware { bits: 16 },
                IommuSupport::Absent,
                PacSupport::Absent,
            ),
        );

        let drv1 = DomainId::new(1);
        let drv_low_ram = DomainId::new(2);
        let drv_low_caps = DomainId::new(3);
        let stream = DmaStreamId::new(0);

        space
            .spawn(
                sample_blueprint(1, SandboxProfile::DMA_DRIVER, 4),
                &mut platform,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(dma_slot) = space
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv1,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };

        let v0 = VirtualPage::from_aligned(0x0080_0000).unwrap();
        let v1 = VirtualPage::from_aligned(0x0080_1000).unwrap();
        let ProcessMemoryOutcome::Allocated(a0) = space
            .apply_memory(
                drv1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v0,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessMemoryOutcome::Allocated(a1) = space
            .apply_memory(
                drv1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v1,
                    access: PageAccess::ReadWrite,
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };

        space.pin_dma_page(drv1, dma_slot, a0.slot()).unwrap();
        space.pin_dma_page(drv1, dma_slot, a1.slot()).unwrap();

        // Crash drv1 with 2 DMA-active frames on the SAME stream -> exactly ONE QuiesceDma(stream):
        let before = platform.recorded_intents().len();
        space
            .advance(
                ProcessStep::ContainFault(PageFaultRecord::new(
                    0x1000,
                    AccessAttempt::Write,
                    FaultKind::PrivilegeViolation,
                )),
                &mut platform,
            )
            .unwrap();
        let quiesce_count = platform.recorded_intents()[before..]
            .iter()
            .filter(|intent| **intent == KernelIntent::QuiesceDma(stream))
            .count();
        assert_eq!(quiesce_count, 1);

        // Spawn restarted driver with RamQuota=1 (too small for 2 quarantined frames) -> atomic rollback:
        space
            .spawn(
                sample_blueprint(2, SandboxProfile::DMA_DRIVER, 1),
                &mut platform,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(low_ram_dma) = space
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv_low_ram,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };
        assert_eq!(
            space.rebind_dma_stream(drv_low_ram, low_ram_dma),
            Err(ProcessFault::Quarantine(QuarantineFault::Memory(
                MemoryFault::Pool(FrameFault::QuotaExceeded)
            )))
        );

        // Spawn restarted driver with cap_quota=2 (1 DmaCap + room for only 1 PageCap, not 2) -> atomic rollback:
        let low_caps_bp = ProcessBlueprint::new(
            SandboxProfile::DMA_DRIVER,
            2,
            ProcessSpec::new(
                TaskBootstrap::new(drv_low_caps, 0x40_0000, 0x40_2000, 3).unwrap(),
                ProcessQuota::new(
                    TimerQuantum::from_millis(1).unwrap(),
                    CpuQuota::new(
                        TimerQuantum::from_millis(2).unwrap(),
                        TimerQuantum::from_millis(10).unwrap(),
                    )
                    .unwrap(),
                    RamQuota::from_pages(4).unwrap(),
                )
                .unwrap(),
            ),
        );
        space.spawn(low_caps_bp, &mut platform).unwrap();
        let ProcessCapOutcome::Granted(low_caps_dma) = space
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv_low_caps,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut platform,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };
        assert_eq!(
            space.rebind_dma_stream(drv_low_caps, low_caps_dma),
            Err(ProcessFault::Capability(CapFault::QuotaExceeded))
        );

        // Both frames remained safely quarantined across both failed rebinds and reclaim cleanly on reset:
        let reclaimed = space
            .reclaim_dma_stream(StreamResetProof::new(stream, NonZeroU64::new(1).unwrap()))
            .unwrap();
        assert_eq!(reclaimed.len(), 2);
        assert!(reclaimed.frames().contains(&a0.frame()));
        assert!(reclaimed.frames().contains(&a1.frame()));
    }
}
