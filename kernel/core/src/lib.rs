#![no_std]
#![forbid(unsafe_code)]

//! `badger-core` — Hardware-blind microkernel core of Badger OS.
//!
//! Designed in strict *Elegant Objects* style:
//! - Hardware-inversion contracts [`Platform`], [`Mmu`], [`Iommu`], [`SocDma`],
//!   [`DmaMapLedger`], [`IrqChip`], [`Timer`], [`CapTable`], [`ContextBank`], [`Schedule`],
//!   [`ProcessSpace`], [`ProcessDma`], [`EndpointBank`], [`DmaQuarantine`], [`DmaFrameGuard`],
//!   and [`EventSource`] (pure domain nouns without `-er` suffixes) with normalized [`KernelEvent`]
//!   inputs, [`HardwareCapabilities`] security-policy derivation, [`HardwareSubstrate`],
//!   [`CapExchange`], [`DomainCapMmu`], [`ProcessTable`], [`IpcPortal`], [`DmaPortal`], and
//!   [`KernelIntent`] commands
//! - Unified single-primitive IPC ([`SyscallPayload`], [`IpcControl`], [`IpcVerb`], [`IpcStatus`],
//!   [`RendezvousEndpointBank`], [`IpcPortal`], [`IpcReaction`]) delivering `6` register words +
//!   atomic zero-copy [`CapTransfer::Move`] / [`CapTransfer::Freeze`] capability handoffs
//! - Preemptive task scheduling ([`RoundRobinSchedule`], [`ProcessSpec`], [`TaskBootstrap`],
//!   [`ScheduleDecision`], [`FaultOutcome`]) and per-process CPU/RAM resource quotas
//!   ([`ProcessQuota`], [`CpuQuota`], [`RamQuota`], [`CpuAccount`], [`ProcessQuotaPageSpace`])
//! - Unforgeable per-process capabilities ([`Capability`], [`PageCap`], [`ChannelCap`],
//!   [`MmioCap`], [`IrqCap`], [`DmaCap`], [`TimerCap`], [`CapRequirement`], [`SandboxProfile`])
//! - Physical frame management ([`FramePool`], [`ContiguousFramePool`], [`FrameSpan`]) and
//!   `1 Writer XOR N Readers` page-ownership state machine ([`PageState`], [`PageSpace`],
//!   [`OwnedPageSpace`]) with compile-time [`core::num::NonZeroU16`] reader guarantees
//! - Compile-time `W^X` [`PageAccess`], [`PageMapping`], [`MonotonicClock`], [`CounterFrequency`],
//!   [`TimerQuantum`], [`CounterClock`], [`EventQueue`], and 4 KiB-aligned [`FrameAddress`] /
//!   [`VirtualPage`] domain objects
//! - Single-point *Tell, Don't Ask* event delivery ([`KernelEvent::deliver`] / [`EventTarget`])
//!   delegating `LiveKernel::step` into composable [`Reaction`] objects
//! - Zero-cost composable **Decorators** ([`AsidCompensatedPlatform`], [`CheckedMmuPlatform`],
//!   [`OwnershipGuardedPlatform`], [`PeriodicTimerPlatform`], [`TracedPlatform`],
//!   [`BoundedDomainMmu`], [`SplitRealmMmu`], [`AsidElidedMmu`], [`SealedKernelMmu`],
//!   [`AliasGuardedMmu`], [`OwnedMmu`], [`TracedMmu`], [`BoundedIrqChip`],
//!   [`DisciplinedIrqChip`], [`StormGuardedIrqChip`], [`TracedIrqChip`],
//!   [`BoundedQuantumTimer`], [`DisciplinedTimer`], [`ElidedArmTimer`], [`ClampedDeltaTimer`],
//!   [`CountedTimer`], [`TracedTimer`], [`TimerIrqEventSource`],
//!   [`BoundedContextBank`], [`DisciplinedContextBank`], [`ElidedSelectContextBank`],
//!   [`SealedContextBank`], [`CountedContextBank`], [`TracedContextBank`],
//!   [`BoundedSchedule`], [`MinBudgetSchedule`], [`CappedTaskSchedule`], [`ClampedTickSchedule`],
//!   [`SealedSchedule`], [`CountedSchedule`], [`TracedSchedule`], [`ScheduledReaction`],
//!   [`BoundedProcessSpace`], [`CappedProcessSpace`], [`WxLifecycleProcessSpace`],
//!   [`SealedProcessSpace`], [`CountedProcessSpace`], [`TracedProcessSpace`],
//!   [`BoundedEndpointBank`], [`CappedEndpointBank`], [`EpochGuardedEndpointBank`],
//!   [`SealedEndpointBank`], [`CountedEndpointBank`], [`TracedEndpointBank`], [`IpcReaction`],
//!   [`SlotBoundedCapTable`], [`QuotaCapTable`], [`KindFilteredCapTable`],
//!   [`FrozenOnlyCapTable`], [`RevocableCapTable`], [`SealedCapTable`],
//!   [`CountedCapTable`], [`TracedCapTable`],
//!   [`PrioritizedEventSource`], [`CappedEventSource`], [`TracedEventSource`],
//!   [`QuotaFramePool`], [`ReservedFramePool`], [`QuarantinedFramePool`],
//!   [`TracedFramePool`], [`DomainQuotaPageSpace`], [`ProcessQuotaPageSpace`], [`TracedPageSpace`],
//!   [`ClockedReaction`], [`ClampedTickReaction`], [`HeartbeatReaction`],
//!   [`AcknowledgedIrqReaction`], [`LoggedFaultReaction`], [`TracedReaction`],
//!   [`CountedReaction`], [`CrLfConsole`], [`SanitizedConsole`], [`TaggedConsole`],
//!   [`CappedConsole`], [`MirroredConsole`], [`BannerKernel`], [`LoggedKernel`],
//!   [`CountedKernel`], [`CountedLiveKernel`]) and **Envelopes** ([`SafeSerialConsole`],
//!   [`CoreReaction`], [`BoundedPageSpace`], [`SafeMmu`], [`SafeIrqChip`], [`SafeTimer`],
//!   [`SafeCapTable`], [`SafeContextBank`], [`SafeSchedule`], [`SafeProcessSpace`],
//!   [`SafeEndpointBank`])
//! - Root Capability Authority / `init` ([`RootAuthority`], [`TableRootAuthority`],
//!   [`BootSequence`], [`ServiceManifest`], [`BootManifest`], [`CapGrantSpec`],
//!   [`CappedRootAuthority`], [`RoleFilteredRootAuthority`], [`SealedRootAuthority`],
//!   [`CountedRootAuthority`], [`TracedRootAuthority`], [`SafeRootAuthority`], [`FakeRootAuthority`])
//! - Strict `W^X` ELF64 parser ([`ElfImage`]) and Flattened DeviceTree (FDT v17) hardware
//!   discovery ([`DeviceTree`], [`FdtBlob`], [`BoardInventory`], [`PhysicalSpan`],
//!   [`BoundedDeviceTree`], [`ReservedBlobDeviceTree`], [`SafeDeviceTree`], [`FakeDeviceTree`])
//! - First-class fail-fast fakes ([`FakePlatform`], [`FakeMmu`], [`FakeIrqChip`], [`FakeTimer`],
//!   [`FakeCapTable`], [`FakeContextBank`], [`FakeSchedule`], [`FakeProcessSpace`], [`FakeEndpointBank`],
//!   [`FakeFramePool`], [`FakeConsole`], [`FakeDeviceTree`]).

pub mod capabilities;
pub mod captable;
pub mod console;
pub mod context;
pub mod dma;
pub mod domain;
pub mod driver;
pub mod elf;
pub mod event;
pub mod fdt;
pub mod frame;
pub mod init;
pub mod iommu;
pub mod ipc;
pub mod irq;
pub mod kernel;
pub mod mmu;
pub mod ownership;
pub mod platform;
pub mod power;
pub mod process;
pub mod quarantine;
pub mod quota;
pub mod reaction;
pub mod schedule;
pub mod timer;

pub use capabilities::{
    AsidSupport, DriverAdmissionPolicy, HardwareCapabilities, IommuSupport, PacSupport,
    TlbDiscipline,
};
pub use captable::{
    AllocatedPageCap, ArrayCapTable, CapExchange, CapFault, CapKind, CapRequirement, CapTable,
    Capability, ChannelCap, ChannelRights, CountedCapTable, DmaCap, DmaStreamId, DomainCapMmu,
    DomainCapPortal, DomainRealm, EndpointId, EpochLookup, EpochRegistry, FakeCapTable,
    FrozenOnlyCapTable, IrqCap, KindFilteredCapTable, MmioCap, PageCap, PageRights, QuotaCapTable,
    RevocableCapTable, RevocationEpoch, RevokeDisposition, SafeCapTable, SandboxProfile,
    SealedCapTable, SlotBoundedCapTable, TimerCap, TimerRights, TracedCapTable, TransferOutcome,
};
pub use console::{
    CappedConsole, Console, CrLfConsole, FakeConsole, MirroredConsole, SafeSerialConsole,
    SanitizedConsole, Scribe, TaggedConsole,
};
pub use context::{
    BoundedContextBank, ContextBank, ContextFault, CountedContextBank, DisciplinedContextBank,
    ElidedSelectContextBank, FakeContextBank, SafeContextBank, SealedContextBank, TaskBootstrap,
    TracedContextBank,
};
pub use dma::{
    AbsentSocDma, BoundedSocDma, CappedSocDma, CountedSocDma, DmaByteRange, DmaControlFault,
    DmaDirection, DmaEngineFault, DmaMapLedger, DmaPortal, DomainIommuBinding, FakeSocDma,
    IommuMapRequest, PurgedIommuStreams, SafeSocDma, SealedSocDma, SocDma, SocDmaBatch,
    SocDmaBatchReceipt, SocDmaCounts, SocDmaReceipt, SocDmaRequest, SocDmaTransfer,
    TableDmaMapLedger, TracedSocDma, DMA_CACHE_LINE_BYTES, MAX_PURGED_IOMMU_STREAMS,
    MAX_SOC_DMA_BATCH,
};
pub use domain::{
    CapSlot, CapTransfer, DomainId, FrameAddress, IpcControl, IpcStatus, IpcVerb, IrqLine,
    MonotonicClock, PageAccess, SyscallPayload, VirtualPage,
};
pub use driver::{
    BoundedIrqLines, CappedIrqLines, CountedIrqLines, DriverPortal, DriverReaction, FakeIrqLines,
    HardwareIrqOutcome, IrqDirective, IrqLines, IrqOrder, IrqRouteFault, PurgedIrqs, SafeIrqLines,
    SealedIrqLines, TableIrqLines, TracedIrqLines, MAX_PURGED_IRQS,
};
pub use elf::{
    ElfFault, ElfImage, ElfMachine, ElfPageSlice, ElfSegment, ElfSegments, SegmentPages,
};
pub use event::{
    AccessAttempt, CappedEventSource, EventQueue, EventSource, EventTarget, FaultKind,
    IrqEventSource, KernelEvent, PageFaultRecord, PrioritizedEventSource, TracedEventSource,
};
pub use fdt::{
    BoardInventory, BoardLabel, BoundedDeviceTree, DeviceKind, DeviceTree, FakeDeviceTree, FdtBlob,
    FdtDeviceTree, FdtFault, FdtHeader, PeripheralEntry, PeripheralList, PhysicalSpan, PsciConduit,
    ReservedBlobDeviceTree, SafeDeviceTree, SpanList,
};
pub use frame::{
    ContiguousFramePool, FakeFramePool, FrameFault, FramePool, FrameSpan, QuarantinedFramePool,
    QuotaFramePool, ReservedFramePool, TracedFramePool,
};
pub use init::{
    AuthorityCounts, BootManifest, BootSequence, BundleReceipt, CapGrantSpec, CappedRootAuthority,
    CountedRootAuthority, EntrySeed, FakeRootAuthority, GrantedCap, InitFault, ManifestFault,
    RevokedService, RoleFilteredRootAuthority, RootAuthority, SafeRootAuthority,
    SealedRootAuthority, ServiceLabel, ServiceManifest, ServiceRole, SpawnReceipt,
    TableRootAuthority, TracedRootAuthority, DEFAULT_MAX_BOOT_SERVICES, MAX_MANIFEST_GRANTS,
    MAX_SERVICE_LABEL_BYTES,
};
pub use iommu::{
    AbsentIommu, BoundedStreamIommu, CappedIommu, CountedIommu, DmaAccess, FakeIommu,
    IoVirtualPage, Iommu, IommuCounts, IommuFault, IommuMapping, SafeIommu, SealedIommu,
    TracedIommu,
};
pub use ipc::{
    BoundedEndpointBank, CappedEndpointBank, CountedEndpointBank, DisplacedDomains, EndpointBank,
    EndpointOrder, EpochGuardedEndpointBank, ExchangePair, FakeEndpointBank, IpcFault, IpcPortal,
    IpcReaction, OriginDisposition, RendezvousDirective, RendezvousEndpointBank, SafeEndpointBank,
    SealedEndpointBank, TargetDisposition, TracedEndpointBank, MAX_DISPLACED_DOMAINS,
};
pub use irq::{
    BoundedIrqChip, DisciplinedIrqChip, FakeIrqChip, IrqChip, IrqFault, SafeIrqChip,
    StormGuardedIrqChip, TracedIrqChip,
};
pub use kernel::{
    ActiveMicrokernel, BannerKernel, BootedKernel, BoundedSystem, CountedKernel, CountedLiveKernel,
    EternalSystem, IdleLiveKernel, Kernel, LiveKernel, LoggedKernel, Microkernel,
};
pub use mmu::{
    AliasGuardedMmu, AsidElidedMmu, BoundedDomainMmu, FakeMmu, Mmu, OwnedMmu, PageMapping, SafeMmu,
    SealedKernelMmu, SplitRealmMmu, TracedMmu,
};
pub use ownership::{
    BoundedPageSpace, DomainQuotaPageSpace, FrameDisposition, MemoryFault, OwnedPageSpace,
    OwnershipFault, OwnershipTransition, PageSpace, PageState, TracedPageSpace,
};
pub use platform::{
    AsidCompensatedPlatform, CheckedMmuPlatform, FakePlatform, HardwareSubstrate, KernelIntent,
    OwnershipGuardedPlatform, PeriodicTimerPlatform, Platform, PlatformFault, TracedPlatform,
};
pub use power::{
    AbsentMachinePower, AvailableMachinePower, CountedMachinePower, FakeMachinePower, MachinePower,
    PowerFault, PowerTransition, SealedMachinePower, TracedMachinePower,
};
pub use process::{
    AdvanceOutcome, BoundedProcessSpace, CappedProcessSpace, CountedProcessSpace, FakeProcessSpace,
    ProcessBlueprint, ProcessCapOp, ProcessCapOutcome, ProcessDma, ProcessFault, ProcessMemoryOp,
    ProcessMemoryOutcome, ProcessSpace, ProcessStep, ProcessTable, SafeProcessSpace,
    SealedProcessSpace, TracedProcessSpace, WxLifecycleProcessSpace,
};
pub use quarantine::{
    BoundedDmaQuarantine, CappedDmaQuarantine, CountedDmaQuarantine, DmaFrameGuard, DmaFrameStatus,
    DmaGuardedPageSpace, DmaPin, DmaQuarantine, FakeDmaQuarantine, QuarantineCommand,
    QuarantineCounts, QuarantineDisposition, QuarantineFault, QuarantinedFrames, SafeDmaQuarantine,
    SealedDmaQuarantine, StreamResetProof, TableDmaQuarantine, TracedDmaQuarantine,
    MAX_QUARANTINED_BATCH,
};
pub use quota::{
    CpuAccount, CpuQuota, ProcessQuota, ProcessQuotaPageSpace, QuotaFault, RamQuota, SliceVerdict,
};
pub use reaction::{
    AcknowledgedIrqReaction, ClampedTickReaction, ClockedReaction, CoreReaction, CountedReaction,
    HeartbeatReaction, IdleReaction, LoggedFaultReaction, Reaction, TimeSource, TracedReaction,
};
pub use schedule::{
    BlockReason, BoundedSchedule, CappedTaskSchedule, ClampedTickSchedule, CountedSchedule,
    ExitReason, FakeSchedule, FaultOutcome, MinBudgetSchedule, ProcessSpec, QuantumWindow,
    RoundRobinSchedule, SafeSchedule, Schedule, ScheduleDecision, ScheduleFault, ScheduledReaction,
    SealedSchedule, SpawnFault, TaskState, TaskTransition, TracedSchedule,
};
pub use timer::{
    ArmState, BoundedQuantumTimer, ClampedDeltaTimer, ComparatorSchedule, CountedTimer,
    CounterClock, CounterFrequency, DisciplinedTimer, ElidedArmTimer, FakeTimer, SafeTimer, Timer,
    TimerFault, TimerIrqEventSource, TimerQuantum, TracedTimer,
};
