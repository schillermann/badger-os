use std::collections::{BTreeMap, VecDeque};
use std::thread;

use badger_core::{
    AsidSupport, CapTransfer, Console, ContextBank, ContextFault, DmaStreamId, DomainId,
    DriverAdmissionPolicy, EventSource, FakeIommu, FakeIrqChip, FakeSocDma, FakeTimer,
    FrameAddress, HardwareCapabilities, IoVirtualPage, Iommu, IommuFault, IommuMapping,
    IommuSupport, IrqLine, KernelEvent, KernelIntent, Mmu, PacSupport, PageAccess, PageMapping,
    Platform, PlatformFault, SafeContextBank, SafeTimer, Scribe, SocDma, SocDmaTransfer,
    SyscallPayload, TaskBootstrap, Timer, TimerIrqEventSource, TimerQuantum, VirtualPage,
};

const MAX_SIM_DOMAINS: u16 = 64;
const SIM_TIMER_IRQ: IrqLine = IrqLine::new(30);
const SIM_MIN_QUANTUM: TimerQuantum = match TimerQuantum::from_micros(50) {
    Some(q) => q,
    None => unreachable!(),
};
const SIM_MAX_QUANTUM: TimerQuantum = match TimerQuantum::from_millis(1_000) {
    Some(q) => q,
    None => unreachable!(),
};

/// Cohesive simulated interrupt-and-timer plane inside [`LinuxSimPlatform`].
struct SimulatedInterrupts {
    irq_chip: FakeIrqChip<64, 16>,
    timer: SafeTimer<FakeTimer<16>>,
}

impl SimulatedInterrupts {
    const fn new() -> Self {
        Self {
            irq_chip: FakeIrqChip::new(),
            timer: SafeTimer::new(
                SIM_MIN_QUANTUM,
                SIM_MAX_QUANTUM,
                FakeTimer::new(SIM_TIMER_IRQ),
            ),
        }
    }

    fn poll_event(&mut self) -> Option<KernelEvent> {
        if let Some(pending) =
            TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
        {
            return Some(pending);
        }
        self.irq_chip.raise_if_unmasked(self.timer.irq_line());
        TimerIrqEventSource::new(&mut self.irq_chip, &mut self.timer).poll_event()
    }
}

/// Software protection-domain translation table implementing [`Mmu`] inside [`LinuxSimPlatform`].
struct SimulatedMmu {
    active_domain: DomainId,
    mappings: BTreeMap<(DomainId, VirtualPage), (FrameAddress, PageAccess)>,
    tlb_flushes: usize,
}

impl SimulatedMmu {
    const fn new() -> Self {
        Self {
            active_domain: DomainId::KERNEL,
            mappings: BTreeMap::new(),
            tlb_flushes: 0,
        }
    }
}

impl Mmu for SimulatedMmu {
    fn activate(&mut self, domain: DomainId) -> Result<(), PlatformFault> {
        self.active_domain = domain;
        Ok(())
    }

    fn map(&mut self, mapping: PageMapping) -> Result<(), PlatformFault> {
        self.mappings.insert(
            (mapping.domain(), mapping.page()),
            (mapping.frame(), mapping.access()),
        );
        Ok(())
    }

    fn unmap(&mut self, domain: DomainId, page: VirtualPage) -> Result<(), PlatformFault> {
        self.mappings
            .remove(&(domain, page))
            .map(|_| ())
            .ok_or(PlatformFault::NotMapped)
    }

    fn flush_tlb(&mut self) -> Result<(), PlatformFault> {
        self.tlb_flushes = self.tlb_flushes.saturating_add(1);
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SimulatedTaskFrame {
    bootstrap: TaskBootstrap,
    registers: SyscallPayload,
}

/// Hosted user-context bank storing simulated `EL0` register frames per [`DomainId`].
struct SimulatedContexts {
    selected: DomainId,
    tasks: BTreeMap<DomainId, SimulatedTaskFrame>,
}

impl SimulatedContexts {
    const fn new() -> Self {
        Self {
            selected: DomainId::KERNEL,
            tasks: BTreeMap::new(),
        }
    }
}

impl ContextBank for SimulatedContexts {
    fn spawn(&mut self, bootstrap: TaskBootstrap) -> Result<(), ContextFault> {
        let initial_regs =
            SyscallPayload::new([bootstrap.arg0(), 0, 0, 0, 0, 0], CapTransfer::None);
        self.tasks.insert(
            bootstrap.domain(),
            SimulatedTaskFrame {
                bootstrap,
                registers: initial_regs,
            },
        );
        Ok(())
    }

    fn select(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.selected = domain;
        Ok(())
    }

    fn imbue_registers(
        &mut self,
        domain: DomainId,
        payload: SyscallPayload,
    ) -> Result<(), ContextFault> {
        let slot = self
            .tasks
            .get_mut(&domain)
            .ok_or(ContextFault::NotSpawned)?;
        slot.registers = payload;
        Ok(())
    }

    fn retire(&mut self, domain: DomainId) -> Result<(), ContextFault> {
        self.tasks.remove(&domain).ok_or(ContextFault::NotSpawned)?;
        if self.selected == domain {
            self.selected = DomainId::KERNEL;
        }
        Ok(())
    }
}

/// Cohesive simulated SoC DMA engine and optional IOMMU/SMMU plane inside [`LinuxSimPlatform`].
struct SimulatedDma {
    soc_engine: FakeSocDma<16>,
    iommu: Option<FakeIommu<16>>,
    quiesced_streams: Vec<DmaStreamId>,
}

impl SimulatedDma {
    const fn new(iommu_present: bool) -> Self {
        Self {
            soc_engine: FakeSocDma::new(),
            iommu: if iommu_present {
                Some(FakeIommu::new())
            } else {
                None
            },
            quiesced_streams: Vec::new(),
        }
    }

    fn quiesce(&mut self, stream: DmaStreamId) {
        self.quiesced_streams.push(stream);
        let _ = self.soc_engine.quiesce(stream);
        if let Some(iommu) = &mut self.iommu {
            let _ = iommu.purge_stream(stream);
        }
    }
}

/// Cohesive protection-domain and user-context plane inside [`LinuxSimPlatform`].
struct SimulatedExecution {
    mmu: SimulatedMmu,
    contexts: SafeContextBank<SimulatedContexts, 1>,
    dma: SimulatedDma,
}

impl SimulatedExecution {
    const fn new(iommu_present: bool) -> Self {
        Self {
            mmu: SimulatedMmu::new(),
            contexts: SafeContextBank::new(MAX_SIM_DOMAINS, SimulatedContexts::new()),
            dma: SimulatedDma::new(iommu_present),
        }
    }
}

/// Synthetic global and domain-scoped trap queue driving deterministic host scenarios.
struct SimulatedEventBus {
    global: VecDeque<KernelEvent>,
    domain_traps: BTreeMap<DomainId, VecDeque<KernelEvent>>,
}

impl SimulatedEventBus {
    const fn new() -> Self {
        Self {
            global: VecDeque::new(),
            domain_traps: BTreeMap::new(),
        }
    }

    fn push_global(&mut self, event: KernelEvent) {
        self.global.push_back(event);
    }

    fn push_domain_trap(&mut self, domain: DomainId, event: KernelEvent) {
        self.domain_traps
            .entry(domain)
            .or_default()
            .push_back(event);
    }

    fn pop_next(&mut self, active_domain: DomainId) -> Option<KernelEvent> {
        if let Some(ev) = self.global.pop_front() {
            return Some(ev);
        }
        if active_domain != DomainId::KERNEL {
            if let Some(queue) = self.domain_traps.get_mut(&active_domain) {
                if let Some(trap) = queue.pop_front() {
                    return Some(trap);
                }
            }
        }
        None
    }

    fn purge_domain(&mut self, domain: DomainId) {
        self.domain_traps.remove(&domain);
    }
}

/// Hosted Linux user-space [`Platform`] emulating protection domains, `EL0` contexts, TLB shootdowns, and timer ticks.
pub struct LinuxSimPlatform {
    capabilities: HardwareCapabilities,
    execution: SimulatedExecution,
    interrupts: SimulatedInterrupts,
    events: SimulatedEventBus,
}

impl LinuxSimPlatform {
    /// Primary code-free constructor binding configurable [`HardwareCapabilities`].
    pub const fn with_capabilities(capabilities: HardwareCapabilities) -> Self {
        let iommu_present = matches!(
            capabilities.bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );
        Self {
            capabilities,
            execution: SimulatedExecution::new(iommu_present),
            interrupts: SimulatedInterrupts::new(),
            events: SimulatedEventBus::new(),
        }
    }

    /// Secondary constructor creating the default Linux host simulator profile
    /// (software-flushed TLB, safe-Rust DMA policy).
    pub const fn new() -> Self {
        Self::with_capabilities(HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        ))
    }

    /// Secondary constructor creating a Linux host simulator profile equipped with a simulated
    /// hardware IOMMU/SMMU (`IommuSupport::HardwareIsolated`).
    pub const fn with_iommu() -> Self {
        Self::with_capabilities(HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::HardwareIsolated,
            PacSupport::Absent,
        ))
    }

    /// Queues a synthetic [`KernelEvent`] for deterministic simulation scenarios.
    pub fn enqueue_event(&mut self, event: KernelEvent) {
        self.events.push_global(event);
    }

    /// Queues a synthetic `EL0` synchronous trap (`Syscall` or `PageFault`) delivered strictly
    /// when `domain` is the currently active protection domain.
    pub fn enqueue_domain_trap(&mut self, domain: DomainId, event: KernelEvent) {
        self.events.push_domain_trap(domain, event);
    }

    /// Returns the currently active simulated [`DomainId`].
    pub const fn active_domain(&self) -> DomainId {
        self.execution.mmu.active_domain
    }

    /// Returns the simulated `(FrameAddress, PageAccess)` mapped at `(domain, page)`.
    #[must_use]
    pub fn mapping_at(
        &self,
        domain: DomainId,
        page: VirtualPage,
    ) -> Option<(FrameAddress, PageAccess)> {
        self.execution.mmu.mappings.get(&(domain, page)).copied()
    }

    /// Returns the number of simulated `FlushTlb` intents executed.
    pub const fn tlb_flushes(&self) -> usize {
        self.execution.mmu.tlb_flushes
    }

    /// Returns hardware DMA stream IDs commanded to quiesce after driver crash/termination.
    #[must_use]
    pub fn quiesced_dma_streams(&self) -> &[DmaStreamId] {
        &self.execution.dma.quiesced_streams
    }

    /// Looks up an active simulated SoC DMA transfer for `(stream, frame)`.
    #[must_use]
    pub fn active_soc_dma(
        &self,
        stream: DmaStreamId,
        frame: FrameAddress,
    ) -> Option<SocDmaTransfer> {
        self.execution.dma.soc_engine.active_transfer(stream, frame)
    }

    /// Returns total simulated SoC DMA transfers submitted so far.
    #[must_use]
    pub const fn soc_dma_submitted(&self) -> usize {
        self.execution.dma.soc_engine.submitted_total()
    }

    /// Looks up an active simulated IOMMU mapping at `(stream, iova)`.
    #[must_use]
    pub fn iommu_mapping_at(
        &self,
        stream: DmaStreamId,
        iova: IoVirtualPage,
    ) -> Option<IommuMapping> {
        self.execution
            .dma
            .iommu
            .as_ref()
            .and_then(|iommu| iommu.mapping_at(stream, iova))
    }

    /// Returns total simulated IOTLB flushes executed (or `0` when IOMMU is absent).
    #[must_use]
    pub fn iotlb_flushes(&self) -> usize {
        self.execution
            .dma
            .iommu
            .as_ref()
            .map_or(0, FakeIommu::iotlb_flushes)
    }
}

impl Default for LinuxSimPlatform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for LinuxSimPlatform {
    fn announce(&self, console: &mut dyn Console) {
        Scribe::new(console).inscribe_line(format_args!(
            "Architecture {} (linux-sim) active in host user-space",
            std::env::consts::ARCH
        ));
    }

    fn capabilities(&self) -> HardwareCapabilities {
        self.capabilities
    }

    fn next_event(&mut self) -> KernelEvent {
        thread::yield_now();
        let active = self.execution.mmu.active_domain;
        self.events
            .pop_next(active)
            .or_else(|| self.interrupts.poll_event())
            .unwrap_or(KernelEvent::IdleWake)
    }

    fn apply(&mut self, intent: KernelIntent) -> Result<(), PlatformFault> {
        match intent {
            KernelIntent::RetireTask(retired) => self.events.purge_domain(retired),
            KernelIntent::QuiesceDma(stream) => {
                self.execution.dma.quiesce(stream);
                return Ok(());
            }
            KernelIntent::SubmitSocDma(transfer) => {
                return self
                    .execution
                    .dma
                    .soc_engine
                    .submit(transfer)
                    .map_err(PlatformFault::DmaEngine);
            }
            KernelIntent::CompleteSocDma { stream, frame } => {
                return self
                    .execution
                    .dma
                    .soc_engine
                    .complete(stream, frame)
                    .map_err(PlatformFault::DmaEngine);
            }
            KernelIntent::MapIommu(mapping) => {
                let iommu = self
                    .execution
                    .dma
                    .iommu
                    .as_mut()
                    .ok_or(PlatformFault::Iommu(IommuFault::NotPresent))?;
                return iommu.map_device(mapping).map_err(PlatformFault::Iommu);
            }
            KernelIntent::UnmapIommu { stream, iova } => {
                let iommu = self
                    .execution
                    .dma
                    .iommu
                    .as_mut()
                    .ok_or(PlatformFault::Iommu(IommuFault::NotPresent))?;
                return iommu
                    .unmap_device(stream, iova)
                    .map_err(PlatformFault::Iommu);
            }
            KernelIntent::PurgeIommuStream(stream) => {
                let iommu = self
                    .execution
                    .dma
                    .iommu
                    .as_mut()
                    .ok_or(PlatformFault::Iommu(IommuFault::NotPresent))?;
                return iommu
                    .purge_stream(stream)
                    .map(|_| ())
                    .map_err(PlatformFault::Iommu);
            }
            KernelIntent::FlushIotlb(stream) => {
                let iommu = self
                    .execution
                    .dma
                    .iommu
                    .as_mut()
                    .ok_or(PlatformFault::Iommu(IommuFault::NotPresent))?;
                return iommu.flush_iotlb(stream).map_err(PlatformFault::Iommu);
            }
            _ => {}
        }
        intent.execute(
            &mut self.execution.mmu,
            &mut self.interrupts.irq_chip,
            &mut self.interrupts.timer,
            &mut self.execution.contexts,
        )
    }
}

#[cfg(test)]
mod tests;
