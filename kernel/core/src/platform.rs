use core::fmt;

use crate::capabilities::{HardwareCapabilities, TlbDiscipline};
use crate::captable::DmaStreamId;
use crate::console::{Console, Scribe, TaggedConsole};
use crate::context::{ContextBank, ContextFault, FakeContextBank, TaskBootstrap};
use crate::dma::{DmaEngineFault, SocDmaTransfer};
use crate::domain::{DomainId, FrameAddress, IrqLine, PageAccess, SyscallPayload, VirtualPage};
use crate::event::{EventSource, KernelEvent};
use crate::iommu::{IoVirtualPage, IommuFault, IommuMapping};
use crate::irq::IrqChip;
use crate::mmu::{Mmu, PageMapping};
use crate::ownership::{FrameDisposition, MemoryFault, OwnershipTransition, PageSpace};
use crate::timer::{Timer, TimerIrqEventSource, TimerQuantum};

/// High-level architectural intent issued by `badger-core` to the active [`Platform`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelIntent {
    /// Switches the active MMU protection domain (`TTBR0` / `satp` / `CR3`) and CPU task selection.
    ActivateDomain(DomainId),
    /// Initializes a clean, zero-scrubbed unprivileged (`EL0`) execution context from `TaskBootstrap`.
    SpawnTask(TaskBootstrap),
    /// Writes a 6-word + [`crate::CapTransfer`] ABI register payload into `domain`'s saved user context.
    ImbueRegisters {
        domain: DomainId,
        payload: SyscallPayload,
    },
    /// Destroys and scrubs `domain`'s unprivileged (`EL0`) execution context.
    RetireTask(DomainId),
    /// Installs or updates a 4 KiB page translation inside `domain` with strict `W^X` `access`.
    MapPage {
        domain: DomainId,
        page: VirtualPage,
        frame: FrameAddress,
        access: PageAccess,
    },
    /// Removes the translation at `page` inside `domain` and invalidates its TLB entry.
    UnmapPage { domain: DomainId, page: VirtualPage },
    /// Flushes non-global TLB entries (emitted transparently on ASID-less silicon).
    FlushTlb,
    /// Signals end-of-interrupt (EOI) completion for `IrqLine` on the interrupt controller.
    AcknowledgeIrq(IrqLine),
    /// Unmasks hardware `IrqLine` on the interrupt controller so signals reach the CPU.
    UnmaskIrq(IrqLine),
    /// Masks hardware `IrqLine` on the interrupt controller (e.g. while a user driver services it).
    MaskIrq(IrqLine),
    /// Arms periodic hardware timer tick delivery at `TimerQuantum` intervals.
    ArmTimer(TimerQuantum),
    /// Masks and disarms hardware timer tick delivery.
    DisarmTimer,
    /// Commands the Platform/Adapter to halt or reset hardware DMA `DmaStreamId` after
    /// a driver crashed or terminated with DMA-active frames in flight (`docs/ARCHITECTURE.md` §6).
    QuiesceDma(DmaStreamId),
    /// Programs a kernel-validated physical transfer onto a central SoC DMA controller
    /// (`docs/ARCHITECTURE.md` §6.2).
    SubmitSocDma(SocDmaTransfer),
    /// Retires a completed SoC DMA transfer descriptor for `(stream, frame)` on the controller.
    CompleteSocDma {
        stream: DmaStreamId,
        frame: FrameAddress,
    },
    /// Installs a 4 KiB device page-table entry inside the hardware IOMMU / ARM SMMU
    /// (`docs/ARCHITECTURE.md` §6.3).
    MapIommu(IommuMapping),
    /// Removes the 4 KiB device translation at `(stream, iova)` from the hardware IOMMU / ARM SMMU.
    UnmapIommu {
        stream: DmaStreamId,
        iova: IoVirtualPage,
    },
    /// Tears down all IOMMU / ARM SMMU device translations for `stream` and invalidates its IOTLB.
    PurgeIommuStream(DmaStreamId),
    /// Invalidates cached IOTLB entries for `stream`.
    FlushIotlb(DmaStreamId),
}

impl fmt::Display for KernelIntent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ActivateDomain(id) => write!(f, "ActivateDomain({})", id.raw()),
            Self::SpawnTask(bootstrap) => write!(f, "SpawnTask({bootstrap})"),
            Self::ImbueRegisters { domain, payload } => write!(
                f,
                "ImbueRegisters(dom={}, w0={:#x}, cap={})",
                domain.raw(),
                payload.words()[0],
                payload.transfer()
            ),
            Self::RetireTask(id) => write!(f, "RetireTask({})", id.raw()),
            Self::MapPage {
                domain,
                page,
                frame,
                access,
            } => write!(
                f,
                "MapPage(dom={}, vpage={:#x}, frame={:#x}, {})",
                domain.raw(),
                page.raw(),
                frame.raw(),
                access
            ),
            Self::UnmapPage { domain, page } => {
                write!(
                    f,
                    "UnmapPage(dom={}, vpage={:#x})",
                    domain.raw(),
                    page.raw()
                )
            }
            Self::FlushTlb => f.write_str("FlushTlb"),
            Self::AcknowledgeIrq(irq) => write!(f, "AcknowledgeIrq({})", irq.raw()),
            Self::UnmaskIrq(irq) => write!(f, "UnmaskIrq({})", irq.raw()),
            Self::MaskIrq(irq) => write!(f, "MaskIrq({})", irq.raw()),
            Self::ArmTimer(quantum) => write!(f, "ArmTimer({quantum})"),
            Self::DisarmTimer => f.write_str("DisarmTimer"),
            Self::QuiesceDma(stream) => write!(f, "QuiesceDma(stream={})", stream.raw()),
            Self::SubmitSocDma(transfer) => write!(f, "SubmitSocDma({transfer})"),
            Self::CompleteSocDma { stream, frame } => write!(
                f,
                "CompleteSocDma(stream={}, frame={:#x})",
                stream.raw(),
                frame.raw()
            ),
            Self::MapIommu(mapping) => write!(f, "MapIommu({mapping})"),
            Self::UnmapIommu { stream, iova } => write!(
                f,
                "UnmapIommu(stream={}, iova={:#x})",
                stream.raw(),
                iova.raw()
            ),
            Self::PurgeIommuStream(stream) => {
                write!(f, "PurgeIommuStream(stream={})", stream.raw())
            }
            Self::FlushIotlb(stream) => write!(f, "FlushIotlb(stream={})", stream.raw()),
        }
    }
}

impl KernelIntent {
    /// Dispatches this intent directly to `mmu`, `irq_chip`, `timer`, or `contexts`
    /// (*Tell, Don't Ask*), eliminating duplicated `match intent` blocks across [`Platform`]s.
    pub fn execute<M: Mmu, I: IrqChip, T: Timer, C: ContextBank>(
        self,
        mmu: &mut M,
        irq_chip: &mut I,
        timer: &mut T,
        contexts: &mut C,
    ) -> Result<(), PlatformFault> {
        match self {
            Self::ActivateDomain(domain) => {
                mmu.activate(domain)?;
                contexts.select(domain).map_err(PlatformFault::Context)
            }
            Self::SpawnTask(bootstrap) => contexts.spawn(bootstrap).map_err(PlatformFault::Context),
            Self::ImbueRegisters { domain, payload } => contexts
                .imbue_registers(domain, payload)
                .map_err(PlatformFault::Context),
            Self::RetireTask(domain) => contexts.retire(domain).map_err(PlatformFault::Context),
            Self::MapPage {
                domain,
                page,
                frame,
                access,
            } => mmu.map(PageMapping::new(domain, page, frame, access)),
            Self::UnmapPage { domain, page } => mmu.unmap(domain, page),
            Self::FlushTlb => mmu.flush_tlb(),
            Self::AcknowledgeIrq(irq) => irq_chip
                .complete(irq)
                .map_err(|_| PlatformFault::InvalidIrq),
            Self::UnmaskIrq(irq) => irq_chip.unmask(irq).map_err(|_| PlatformFault::InvalidIrq),
            Self::MaskIrq(irq) => irq_chip.mask(irq).map_err(|_| PlatformFault::InvalidIrq),
            Self::ArmTimer(quantum) => {
                timer
                    .arm(quantum)
                    .map_err(|_| PlatformFault::InvalidTimerQuantum)?;
                irq_chip
                    .unmask(timer.irq_line())
                    .map_err(|_| PlatformFault::InvalidIrq)
            }
            Self::DisarmTimer => {
                irq_chip
                    .mask(timer.irq_line())
                    .map_err(|_| PlatformFault::InvalidIrq)?;
                timer
                    .disarm()
                    .map_err(|_| PlatformFault::InvalidTimerQuantum)
            }
            Self::QuiesceDma(_) => Ok(()),
            Self::SubmitSocDma(_) | Self::CompleteSocDma { .. } => {
                Err(PlatformFault::DmaEngine(DmaEngineFault::NotPresent))
            }
            Self::MapIommu(_)
            | Self::UnmapIommu { .. }
            | Self::PurgeIommuStream(_)
            | Self::FlushIotlb(_) => Err(PlatformFault::Iommu(IommuFault::NotPresent)),
        }
    }
}

/// Cohesive 4-plane silicon substrate ([`Mmu`] + [`IrqChip`] + [`Timer`] + [`ContextBank`]).
///
/// Unifies [`KernelIntent`] execution, active `EL0` user-context dispatch, and
/// [`TimerIrqEventSource`] interrupt/tick polling without leaking internal getters.
pub struct HardwareSubstrate<M, I, T, C = FakeContextBank<16>> {
    mmu: M,
    irq_chip: I,
    timer: T,
    contexts: C,
}

impl<M, I, T, C> HardwareSubstrate<M, I, T, C> {
    /// Primary code-free constructor binding `mmu`, `irq_chip`, `timer`, and `contexts`.
    pub const fn with_contexts(mmu: M, irq_chip: I, timer: T, contexts: C) -> Self {
        Self {
            mmu,
            irq_chip,
            timer,
            contexts,
        }
    }
}

impl<M, I, T> HardwareSubstrate<M, I, T, FakeContextBank<16>> {
    /// Secondary code-free constructor binding `mmu`, `irq_chip`, and `timer` with an idle [`FakeContextBank`].
    pub const fn new(mmu: M, irq_chip: I, timer: T) -> Self {
        Self::with_contexts(mmu, irq_chip, timer, FakeContextBank::new())
    }
}

impl<M: Mmu, I: IrqChip, T: Timer, C: ContextBank> HardwareSubstrate<M, I, T, C> {
    /// Executes `intent` against the encapsulated `mmu`, `irq_chip`, `timer`, and `contexts`.
    pub fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        intent.execute(
            &mut self.mmu,
            &mut self.irq_chip,
            &mut self.timer,
            &mut self.contexts,
        )
    }
}

impl<M, I: IrqChip, T: Timer, C: EventSource> EventSource for HardwareSubstrate<M, I, T, C> {
    fn poll_event(&mut self) -> Option<KernelEvent> {
        if let Some(pending_irq) =
            TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
        {
            return Some(pending_irq);
        }
        if let Some(user_trap) = self.contexts.poll_event() {
            return Some(user_trap);
        }
        TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
    }
}

/// Failure reason returned when a [`Platform`] cannot fulfill a [`KernelIntent`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformFault {
    /// Hardware MMU page tables have not been initialized yet (early bootstrap stage).
    MmuNotReady,
    /// Platform ran out of internal page-table or tracking descriptor frames.
    PageTableExhausted,
    /// `UnmapPage` targeted a virtual page that had no active mapping.
    NotMapped,
    /// Attempted to install a translation at the `0x0` null guard page.
    NullPageForbidden,
    /// RAM mapping targeted a physical frame not currently owned in [`PageSpace`].
    UnownedFrame,
    /// Mapping violates Badger OS's `1 Writer XOR N Readers` physical frame ownership law.
    FrameAliasForbidden,
    /// Requested [`DomainId`] exceeds the MMU's supported protection-domain table capacity.
    InvalidDomain,
    /// Requested [`VirtualPage`] violates canonical or kernel/user realm partitioning.
    InvalidVirtualAddress,
    /// Post-boot mutation (`map` / `unmap`) targeted the sealed kernel protection domain.
    KernelSealed,
    /// Unknown or unroutable hardware interrupt line.
    InvalidIrq,
    /// Requested [`TimerQuantum`] or timer state transition was rejected by the [`Timer`].
    InvalidTimerQuantum,
    /// Unprivileged execution-context lifecycle fault reported by [`ContextBank`].
    Context(ContextFault),
    /// Hardware IOMMU / ARM SMMU fault reported during device page-table management.
    Iommu(IommuFault),
    /// Central SoC DMA controller fault reported during transfer submission or quiesce.
    DmaEngine(DmaEngineFault),
}

/// Hardware-inversion contract separating `badger-core` from CPU/MMU/IRQ silicon details.
///
/// Named as a pure domain noun (`Platform` rather than `-er`) in *Elegant Objects* style.
/// Concrete implementations (`Aarch64Platform`, `LinuxSimPlatform`, [`FakePlatform`]) compose
/// cleanly with decorators such as [`AsidCompensatedPlatform`], [`CheckedMmuPlatform`], and
/// [`TracedPlatform`].
pub trait Platform {
    /// Reports the active CPU architecture and execution ring onto `console` (*Tell, Don't Ask*).
    fn announce(&self, console: &mut dyn Console);

    /// Returns the negotiated silicon feature and security-enforcement profile.
    fn capabilities(&self) -> HardwareCapabilities;

    /// Awaits or polls the next normalized [`KernelEvent`] from the hardware or simulator.
    fn next_event(&mut self) -> KernelEvent;

    /// Applies a protection-domain, MMU, or interrupt [`KernelIntent`].
    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault>;
}

impl<P: Platform + ?Sized> Platform for &mut P {
    fn announce(&self, console: &mut dyn Console) {
        (**self).announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        (**self).capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        (**self).next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        (**self).apply(intent)
    }
}

/// Compensating [`Platform`] decorator transparently handling missing hardware ASIDs.
///
/// Implements the fallback rule in `docs/ARCHITECTURE.md` without polluting `badger-core`:
/// - Elides redundant `ActivateDomain` calls when the target domain is already active.
/// - Automatically appends `KernelIntent::FlushTlb` on domain switches when the underlying
///   silicon reports [`TlbDiscipline::FlushOnDomainSwitch`].
pub struct AsidCompensatedPlatform<P> {
    active_domain: DomainId,
    origin: P,
}

impl<P> AsidCompensatedPlatform<P> {
    /// Primary code-free constructor binding `active_domain` and `origin`.
    pub const fn with_domain(active_domain: DomainId, origin: P) -> Self {
        Self {
            active_domain,
            origin,
        }
    }

    /// Secondary constructor wrapping `origin` starting in [`DomainId::KERNEL`].
    pub const fn new(origin: P) -> Self {
        Self::with_domain(DomainId::KERNEL, origin)
    }
}

impl<P: Platform> Platform for AsidCompensatedPlatform<P> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::ActivateDomain(target) if target == self.active_domain => Ok(()),
            KernelIntent::ActivateDomain(target) => {
                self.origin.apply(KernelIntent::ActivateDomain(target))?;
                self.active_domain = target;
                if self.origin.capabilities().tlb_discipline() == TlbDiscipline::FlushOnDomainSwitch
                {
                    self.origin.apply(KernelIntent::FlushTlb)?;
                }
                Ok(())
            }
            KernelIntent::SpawnTask(bootstrap) if bootstrap.domain() == self.active_domain => {
                self.origin.apply(intent)?;
                self.origin
                    .apply(KernelIntent::ActivateDomain(self.active_domain))
            }
            KernelIntent::RetireTask(retired) if retired == self.active_domain => {
                self.origin.apply(intent)?;
                self.origin
                    .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))?;
                self.active_domain = DomainId::KERNEL;
                if self.origin.capabilities().tlb_discipline() == TlbDiscipline::FlushOnDomainSwitch
                {
                    self.origin.apply(KernelIntent::FlushTlb)?;
                }
                Ok(())
            }
            other => self.origin.apply(other),
        }
    }
}

/// Active virtual-to-physical translation entry tracked inside [`MappingTable`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActiveMapping {
    domain: DomainId,
    page: VirtualPage,
    frame: FrameAddress,
    access: PageAccess,
}

impl ActiveMapping {
    const PLACEHOLDER: Self = Self {
        domain: DomainId::KERNEL,
        page: VirtualPage::NULL,
        frame: FrameAddress::from_frame_index(0),
        access: PageAccess::ReadOnly,
    };
}

/// Fixed-capacity `no_std` shadow table validating MMU ownership invariants.
struct MappingTable<const N: usize> {
    entries: [ActiveMapping; N],
    len: usize,
}

impl<const N: usize> MappingTable<N> {
    const fn new() -> Self {
        Self {
            entries: [ActiveMapping::PLACEHOLDER; N],
            len: 0,
        }
    }

    fn active(&self) -> &[ActiveMapping] {
        &self.entries[..self.len]
    }

    fn slot_of(&self, domain: DomainId, page: VirtualPage) -> Option<usize> {
        self.active()
            .iter()
            .position(|entry| entry.domain == domain && entry.page == page)
    }

    fn validate_map(
        &self,
        domain: DomainId,
        page: VirtualPage,
        frame: FrameAddress,
        access: PageAccess,
    ) -> Result<Option<usize>, PlatformFault> {
        if page.is_null() {
            return Err(PlatformFault::NullPageForbidden);
        }

        let existing_slot = self.slot_of(domain, page);
        if existing_slot.is_none() && self.len >= N {
            return Err(PlatformFault::PageTableExhausted);
        }

        let aliases_frame = self.active().iter().enumerate().any(|(idx, other)| {
            Some(idx) != existing_slot
                && other.frame == frame
                && !access.coexists_with(other.access)
        });

        if aliases_frame {
            return Err(PlatformFault::FrameAliasForbidden);
        }

        Ok(existing_slot)
    }

    fn commit_map(&mut self, slot: Option<usize>, mapping: ActiveMapping) {
        match slot {
            Some(idx) => self.entries[idx] = mapping,
            None => {
                self.entries[self.len] = mapping;
                self.len += 1;
            }
        }
    }

    fn commit_unmap(&mut self, slot: usize) {
        self.len -= 1;
        self.entries[slot] = self.entries[self.len];
    }
}

/// Invariant-enforcing [`Platform`] decorator guarding MMU safety laws around `origin`.
///
/// Enforces:
/// - **Zero-page guard:** Mapping [`VirtualPage::NULL`] (`0x0`) is rejected with
///   [`PlatformFault::NullPageForbidden`].
/// - **`1 Writer XOR N Readers`:** Simultaneous mappings of the same [`FrameAddress`] must
///   satisfy [`PageAccess::coexists_with`], rejecting writable or MMIO aliases with
///   [`PlatformFault::FrameAliasForbidden`].
/// - **Strict unmap discipline:** Unmapping a non-existent `(domain, page)` returns
///   [`PlatformFault::NotMapped`] before touching hardware.
pub struct CheckedMmuPlatform<P, const MAX_MAPPINGS: usize> {
    mappings: MappingTable<MAX_MAPPINGS>,
    origin: P,
}

impl<P, const MAX_MAPPINGS: usize> CheckedMmuPlatform<P, MAX_MAPPINGS> {
    /// Wraps `origin` with a fixed-capacity `no_std` MMU invariant table.
    pub const fn new(origin: P) -> Self {
        Self {
            mappings: MappingTable::new(),
            origin,
        }
    }

    /// Returns the number of active page translations currently tracked.
    pub const fn active_mappings(&self) -> usize {
        self.mappings.len
    }
}

impl<P: Platform, const MAX_MAPPINGS: usize> Platform for CheckedMmuPlatform<P, MAX_MAPPINGS> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::MapPage {
                domain,
                page,
                frame,
                access,
            } => {
                let slot = self.mappings.validate_map(domain, page, frame, access)?;
                self.origin.apply(intent)?;
                self.mappings.commit_map(
                    slot,
                    ActiveMapping {
                        domain,
                        page,
                        frame,
                        access,
                    },
                );
                Ok(())
            }
            KernelIntent::UnmapPage { domain, page } => {
                let slot = self
                    .mappings
                    .slot_of(domain, page)
                    .ok_or(PlatformFault::NotMapped)?;
                self.origin.apply(intent)?;
                self.mappings.commit_unmap(slot);
                Ok(())
            }
            other => self.origin.apply(other),
        }
    }
}

/// Diagnostic [`Platform`] decorator logging every applied [`KernelIntent`] onto a [`Console`].
pub struct TracedPlatform<P, C> {
    origin: P,
    trace_console: C,
}

impl<P, C> TracedPlatform<P, C> {
    /// Wraps `origin` so every [`Platform::apply`] call is recorded onto `trace_console`.
    pub const fn new(origin: P, trace_console: C) -> Self {
        Self {
            origin,
            trace_console,
        }
    }
}

impl<P: Platform, C: Console> Platform for TracedPlatform<P, C> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        let outcome = self.origin.apply(intent);
        Scribe::new(TaggedConsole::new(&mut self.trace_console, "[INTENT] "))
            .inscribe_line(format_args!("{intent} -> {outcome:?}"));
        outcome
    }
}

/// [`Platform`] decorator verifying [`KernelIntent::MapPage`] translations against [`PageSpace`].
///
/// Implements both [`Platform`] and [`PageSpace`] so callers never need internal getters:
/// - RAM mappings (`ReadOnly`, `ReadWrite`, `ReadExecute`) must reference an owned frame
///   authorized by [`PageSpace::authorize_mapping`].
/// - Peripheral [`PageAccess::DeviceMmio`] mappings must never alias tracked RAM frames.
pub struct OwnershipGuardedPlatform<P, S> {
    space: S,
    origin: P,
}

impl<P, S> OwnershipGuardedPlatform<P, S> {
    /// Code-free constructor binding `space` and `origin`.
    pub const fn new(space: S, origin: P) -> Self {
        Self { space, origin }
    }
}

impl<P: Platform, S: PageSpace> Platform for OwnershipGuardedPlatform<P, S> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        if let KernelIntent::MapPage {
            domain,
            page,
            frame,
            access,
        } = intent
        {
            if page.is_null() {
                return Err(PlatformFault::NullPageForbidden);
            }
            self.space
                .authorize_mapping(frame, domain, access)
                .map_err(|fault| match fault {
                    MemoryFault::UntrackedFrame => PlatformFault::UnownedFrame,
                    _ => PlatformFault::FrameAliasForbidden,
                })?;
        }
        self.origin.apply(intent)
    }
}

impl<P, S: PageSpace> PageSpace for OwnershipGuardedPlatform<P, S> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.space.allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        self.space.transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        self.space.release_frame(frame, caller)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        self.space.authorize_mapping(frame, domain, access)
    }
}

/// Structural bootstrap timer-arming state inside [`PeriodicTimerPlatform`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BootTimerState {
    Unarmed(TimerQuantum),
    Armed,
}

/// [`Platform`] decorator arming periodic hardware timer ticks at `quantum` upon
/// bootstrap [`DomainId::KERNEL`] activation.
///
/// Keeps `Microkernel::boot` policy-free while allowing bare-metal and simulated systems
/// to opt into periodic hardware timer ticks declaratively via Decorator composition.
pub struct PeriodicTimerPlatform<P> {
    state: BootTimerState,
    origin: P,
}

impl<P> PeriodicTimerPlatform<P> {
    const fn with_state(state: BootTimerState, origin: P) -> Self {
        Self { state, origin }
    }

    /// Secondary code-free constructor scheduling `quantum` upon bootstrap domain activation.
    pub const fn new(quantum: TimerQuantum, origin: P) -> Self {
        Self::with_state(BootTimerState::Unarmed(quantum), origin)
    }
}

impl<P: Platform> PeriodicTimerPlatform<P> {
    fn ensure_armed(&mut self) -> Result<(), PlatformFault> {
        if let BootTimerState::Unarmed(quantum) = self.state {
            self.origin.apply(KernelIntent::ArmTimer(quantum))?;
            self.state = BootTimerState::Armed;
        }
        Ok(())
    }
}

impl<P: Platform> Platform for PeriodicTimerPlatform<P> {
    fn announce(&self, console: &mut dyn Console) {
        self.origin.announce(console);
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.origin.capabilities()
    }

    fn next_event(&mut self) -> KernelEvent {
        self.ensure_armed()
            .expect("PeriodicTimerPlatform failed to arm bootstrap timer");
        self.origin.next_event()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match (self.state, intent) {
            (BootTimerState::Unarmed(_), KernelIntent::ActivateDomain(DomainId::KERNEL)) => {
                self.origin.apply(intent)?;
                self.ensure_armed()
            }
            (BootTimerState::Unarmed(_), KernelIntent::ArmTimer(_) | KernelIntent::DisarmTimer) => {
                self.origin.apply(intent)?;
                self.state = BootTimerState::Armed;
                Ok(())
            }
            _ => self.origin.apply(intent),
        }
    }
}

impl<P: PageSpace> PageSpace for PeriodicTimerPlatform<P> {
    fn allocate_exclusive(&mut self, owner: DomainId) -> Result<FrameAddress, MemoryFault> {
        self.origin.allocate_exclusive(owner)
    }

    fn transition(
        &mut self,
        frame: FrameAddress,
        change: OwnershipTransition,
    ) -> Result<(), MemoryFault> {
        self.origin.transition(frame, change)
    }

    fn release_frame(
        &mut self,
        frame: FrameAddress,
        caller: DomainId,
    ) -> Result<FrameDisposition, MemoryFault> {
        self.origin.release_frame(frame, caller)
    }

    fn authorize_mapping(
        &self,
        frame: FrameAddress,
        domain: DomainId,
        access: PageAccess,
    ) -> Result<(), MemoryFault> {
        self.origin.authorize_mapping(frame, domain, access)
    }
}

/// Scripted `no_std` queue of [`KernelEvent`]s replayed by [`FakePlatform`].
struct EventScript<const N: usize> {
    events: [KernelEvent; N],
    len: usize,
    cursor: usize,
    polls: usize,
}

impl<const N: usize> EventScript<N> {
    const fn new() -> Self {
        Self {
            events: [KernelEvent::IdleWake; N],
            len: 0,
            cursor: 0,
            polls: 0,
        }
    }

    fn push(&mut self, event: KernelEvent) {
        assert!(self.len < N, "FakePlatform scripted event queue exhausted");
        self.events[self.len] = event;
        self.len += 1;
    }

    fn next(&mut self) -> KernelEvent {
        self.polls += 1;
        if self.cursor < self.len {
            let ev = self.events[self.cursor];
            self.cursor += 1;
            ev
        } else {
            KernelEvent::IdleWake
        }
    }
}

/// Fail-fast `no_std` journal recording [`KernelIntent`]s applied to [`FakePlatform`].
struct IntentJournal<const N: usize> {
    entries: [KernelIntent; N],
    len: usize,
}

impl<const N: usize> IntentJournal<N> {
    const fn new() -> Self {
        Self {
            entries: [KernelIntent::FlushTlb; N],
            len: 0,
        }
    }

    fn record(&mut self, intent: KernelIntent) {
        assert!(self.len < N, "FakePlatform intent log exhausted");
        self.entries[self.len] = intent;
        self.len += 1;
    }

    fn as_slice(&self) -> &[KernelIntent] {
        &self.entries[..self.len]
    }
}

/// First-class fake [`Platform`] (`FakePlatform`) for deterministic `no_std` unit testing.
///
/// Replays a scripted sequence of `KernelEvent`s (defaulting to [`KernelEvent::IdleWake`]
/// once exhausted) and records every issued [`KernelIntent`] with fail-fast capacity checks.
pub struct FakePlatform<const MAX_EVENTS: usize, const MAX_INTENTS: usize> {
    banner: (&'static str, &'static str),
    capabilities: HardwareCapabilities,
    script: EventScript<MAX_EVENTS>,
    journal: IntentJournal<MAX_INTENTS>,
}

impl<const MAX_EVENTS: usize, const MAX_INTENTS: usize> FakePlatform<MAX_EVENTS, MAX_INTENTS> {
    /// Constructs a fake platform with the given identity labels and [`HardwareCapabilities`].
    pub const fn new(
        architecture: &'static str,
        privilege: &'static str,
        capabilities: HardwareCapabilities,
    ) -> Self {
        Self {
            banner: (architecture, privilege),
            capabilities,
            script: EventScript::new(),
            journal: IntentJournal::new(),
        }
    }

    /// Enqueues a scripted [`KernelEvent`] to be returned by [`Platform::next_event`].
    pub fn push_event(&mut self, event: KernelEvent) {
        self.script.push(event);
    }

    /// Returns the recorded slice of [`KernelIntent`]s applied so far.
    pub fn recorded_intents(&self) -> &[KernelIntent] {
        self.journal.as_slice()
    }

    /// Returns the total number of [`Platform::next_event`] polls performed.
    pub const fn poll_count(&self) -> usize {
        self.script.polls
    }
}

impl<const MAX_EVENTS: usize, const MAX_INTENTS: usize> Platform
    for FakePlatform<MAX_EVENTS, MAX_INTENTS>
{
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} active in {}",
            self.banner.0, self.banner.1
        ));
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities
    }

    fn next_event(&mut self) -> KernelEvent {
        self.script.next()
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        self.journal.record(intent);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::{AsidSupport, IommuSupport, PacSupport};
    use crate::console::FakeConsole;

    #[test]
    fn asid_compensated_decorator_injects_tlb_flush_only_when_asids_are_absent() {
        let no_asid_caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FakePlatform::<4, 8>::new("riscv64", "S-Mode", no_asid_caps);
        {
            let mut decorated = AsidCompensatedPlatform::new(&mut raw);
            // Switching to already-active KERNEL domain (0) is elided:
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .unwrap();
            // Switching to domain 1 emits ActivateDomain(1) + compensating FlushTlb:
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::new(1)))
                .unwrap();
        }
        assert_eq!(
            raw.recorded_intents(),
            &[
                KernelIntent::ActivateDomain(DomainId::new(1)),
                KernelIntent::FlushTlb,
            ]
        );
    }

    #[test]
    fn asid_compensated_decorator_skips_tlb_flush_when_hardware_asids_exist() {
        let hw_asid_caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Hardware,
        );
        let mut raw = FakePlatform::<4, 8>::new("aarch64", "EL1", hw_asid_caps);
        {
            let mut decorated = AsidCompensatedPlatform::new(&mut raw);
            decorated
                .apply(KernelIntent::ActivateDomain(DomainId::new(2)))
                .unwrap();
        }
        assert_eq!(
            raw.recorded_intents(),
            &[KernelIntent::ActivateDomain(DomainId::new(2))]
        );
    }

    #[test]
    fn checked_mmu_decorator_guards_null_page_and_enforces_one_writer_xor_n_readers() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 8 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FakePlatform::<2, 8>::new("fake64", "EL1", caps);
        let dom_a = DomainId::new(1);
        let dom_b = DomainId::new(2);
        let vpage = VirtualPage::from_page_number(4);
        let shared_frame = FrameAddress::from_frame_index(10);

        let mut checked = CheckedMmuPlatform::<_, 4>::new(&mut raw);

        // Mapping virtual page 0x0 is rejected before reaching hardware:
        assert_eq!(
            checked.apply(KernelIntent::MapPage {
                domain: dom_a,
                page: VirtualPage::NULL,
                frame: shared_frame,
                access: PageAccess::ReadOnly,
            }),
            Err(PlatformFault::NullPageForbidden)
        );

        // Exclusive ReadWrite mapping succeeds in dom_a:
        checked
            .apply(KernelIntent::MapPage {
                domain: dom_a,
                page: vpage,
                frame: shared_frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // Any second mapping (even ReadOnly) of an Exclusive frame is forbidden:
        assert_eq!(
            checked.apply(KernelIntent::MapPage {
                domain: dom_b,
                page: vpage,
                frame: shared_frame,
                access: PageAccess::ReadOnly,
            }),
            Err(PlatformFault::FrameAliasForbidden)
        );

        // Freezing dom_a's mapping in-place to ReadOnly allows dom_b to share ReadOnly:
        checked
            .apply(KernelIntent::MapPage {
                domain: dom_a,
                page: vpage,
                frame: shared_frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();
        checked
            .apply(KernelIntent::MapPage {
                domain: dom_b,
                page: vpage,
                frame: shared_frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();
        assert_eq!(checked.active_mappings(), 2);

        // Unmapping both releases ownership and catches redundant unmaps:
        checked
            .apply(KernelIntent::UnmapPage {
                domain: dom_a,
                page: vpage,
            })
            .unwrap();
        checked
            .apply(KernelIntent::UnmapPage {
                domain: dom_b,
                page: vpage,
            })
            .unwrap();
        assert_eq!(
            checked.apply(KernelIntent::UnmapPage {
                domain: dom_b,
                page: vpage,
            }),
            Err(PlatformFault::NotMapped)
        );
        assert_eq!(checked.active_mappings(), 0);
    }

    #[test]
    fn traced_platform_decorator_logs_applied_intents() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 8 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FakePlatform::<2, 4>::new("fake64", "EL1", caps);
        let mut trace = FakeConsole::<256>::new();
        {
            let mut traced = TracedPlatform::new(&mut raw, &mut trace);
            traced
                .apply(KernelIntent::AcknowledgeIrq(IrqLine::new(27)))
                .unwrap();
        }
        assert_eq!(
            trace.text().unwrap(),
            "[INTENT] AcknowledgeIrq(27) -> Ok(())\n"
        );
    }

    #[test]
    fn ownership_guarded_platform_enforces_exclusive_and_frozen_page_states() {
        use crate::frame::{FakeFramePool, FrameSpan};
        use crate::ownership::OwnedPageSpace;

        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FakePlatform::<2, 8>::new("aarch64", "EL1", caps);
        let span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 2);
        let mut pool = FakeFramePool::<2>::new();
        pool.seed_span(span);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_page_number(8);

        let mut guarded =
            OwnershipGuardedPlatform::new(OwnedPageSpace::<_, 2>::new(pool), &mut raw);

        // Unallocated frame cannot be mapped as RAM:
        assert_eq!(
            guarded.apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame: FrameAddress::from_aligned(0x4000_0000).unwrap(),
                access: PageAccess::ReadWrite,
            }),
            Err(PlatformFault::UnownedFrame)
        );

        // Allocate Exclusive to dom1: dom1 can map ReadWrite, dom2 cannot map at all,
        // and RAM cannot be mapped with DeviceMmio attributes:
        let frame = guarded.allocate_exclusive(dom1).unwrap();
        guarded
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();
        assert_eq!(
            guarded.apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            }),
            Err(PlatformFault::FrameAliasForbidden)
        );
        assert_eq!(
            guarded.apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::DeviceMmio,
            }),
            Err(PlatformFault::FrameAliasForbidden)
        );

        // Freeze + share enables ReadExecute in dom2 while forbidding ReadWrite:
        guarded
            .transition(frame, OwnershipTransition::Freeze { owner: dom1 })
            .unwrap();
        guarded
            .transition(frame, OwnershipTransition::ShareFrozen)
            .unwrap();
        guarded
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadExecute,
            })
            .unwrap();
        assert_eq!(
            guarded.apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            }),
            Err(PlatformFault::FrameAliasForbidden)
        );
    }

    #[test]
    fn hardware_substrate_executes_timer_intents_and_demuxes_timer_ticks() {
        use crate::irq::{FakeIrqChip, SafeIrqChip};
        use crate::mmu::FakeMmu;
        use crate::timer::{FakeTimer, SafeTimer};

        let ppi = IrqLine::new(30);
        let min_q = TimerQuantum::from_micros(100).unwrap();
        let max_q = TimerQuantum::from_millis(1_000).unwrap();
        let ten_ms = TimerQuantum::from_millis(10).unwrap();

        let mmu = FakeMmu::<8>::new();
        let mut raw_irq = FakeIrqChip::<64, 8>::new();
        raw_irq.raise(ppi);

        let mut raw_timer = FakeTimer::<4>::new(ppi);
        raw_timer.queue_tick(10_000_000);

        let mut substrate = HardwareSubstrate::new(
            mmu,
            SafeIrqChip::<_, 4>::new(64, &mut raw_irq),
            SafeTimer::new(min_q, max_q, &mut raw_timer),
        );

        // Out-of-bounds quantum fails before unmasking IRQ line:
        let one_us = TimerQuantum::from_micros(1).unwrap();
        assert_eq!(
            substrate.apply(KernelIntent::ArmTimer(one_us)),
            Err(PlatformFault::InvalidTimerQuantum)
        );
        assert_eq!(substrate.poll_event(), None);

        // Valid ArmTimer arms comparator and unmasks PPI 30 -> yields TimerTick + EOI:
        substrate.apply(KernelIntent::ArmTimer(ten_ms)).unwrap();
        assert_eq!(
            substrate.poll_event(),
            Some(KernelEvent::TimerTick {
                delta_ns: 10_000_000
            })
        );

        substrate.apply(KernelIntent::DisarmTimer).unwrap();
        assert_eq!(raw_irq.completed_count(), 1);
        assert_eq!(raw_timer.disarm_count(), 1);
    }

    #[test]
    fn periodic_timer_platform_arms_timer_once_on_bootstrap_kernel_activation() {
        let caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        let mut raw = FakePlatform::<2, 8>::new("aarch64", "EL1", caps);
        let ten_ms = TimerQuantum::from_millis(10).unwrap();

        {
            let mut periodic =
                PeriodicTimerPlatform::new(ten_ms, AsidCompensatedPlatform::new(&mut raw));
            periodic
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .unwrap();
            periodic
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .unwrap();
        }

        assert_eq!(raw.recorded_intents(), &[KernelIntent::ArmTimer(ten_ms)]);

        // Also commutes when wrapped inside AsidCompensatedPlatform:
        let mut inner_raw = FakePlatform::<2, 8>::new("aarch64", "EL1", caps);
        {
            let mut reversed =
                AsidCompensatedPlatform::new(PeriodicTimerPlatform::new(ten_ms, &mut inner_raw));
            reversed
                .apply(KernelIntent::ActivateDomain(DomainId::KERNEL))
                .unwrap();
            assert_eq!(reversed.next_event(), KernelEvent::IdleWake);
            assert_eq!(reversed.next_event(), KernelEvent::IdleWake);
        }
        assert_eq!(
            inner_raw.recorded_intents(),
            &[KernelIntent::ArmTimer(ten_ms)]
        );
    }
}
