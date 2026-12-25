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
mod tests {
    use super::*;
    use badger_core::{
        AccessAttempt, AsidCompensatedPlatform, BoundedPageSpace, CheckedMmuPlatform, CoreReaction,
        CpuQuota, ExitReason, FakeConsole, FaultKind, FrameDisposition, FrameSpan, Kernel,
        LiveKernel, Microkernel, OwnershipGuardedPlatform, OwnershipTransition, PageFaultRecord,
        PageSpace, PeriodicTimerPlatform, ProcessBlueprint, ProcessFault, ProcessMemoryOp,
        ProcessQuota, ProcessSpace, ProcessSpec, ProcessStep, ProcessTable, RamQuota,
        RoundRobinSchedule, SafeProcessSpace, SandboxProfile, ScheduledReaction, TaskTransition,
    };

    #[test]
    fn linux_sim_platform_tracks_mappings_and_compensates_missing_asid() {
        let mut sim = LinuxSimPlatform::new();
        assert_eq!(sim.active_domain(), DomainId::KERNEL);

        let dom1 = DomainId::new(1);
        let vpage = VirtualPage::from_page_number(16);
        let frame = FrameAddress::from_frame_index(64);

        {
            let mut decorated =
                CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim));
            decorated.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
            decorated
                .apply(KernelIntent::MapPage {
                    domain: dom1,
                    page: vpage,
                    frame,
                    access: PageAccess::ReadWrite,
                })
                .unwrap();
        }

        assert_eq!(sim.active_domain(), dom1);
        assert_eq!(sim.tlb_flushes(), 1);
        assert_eq!(
            sim.mapping_at(dom1, vpage),
            Some((frame, PageAccess::ReadWrite))
        );

        sim.apply(KernelIntent::UnmapPage {
            domain: dom1,
            page: vpage,
        })
        .unwrap();
        assert_eq!(
            sim.apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            }),
            Err(PlatformFault::NotMapped)
        );
    }

    #[test]
    fn decorated_linux_sim_enforces_zero_copy_move_and_frozen_sharing() {
        let mut sim = LinuxSimPlatform::new();
        let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x4000_0000).unwrap(), 16);
        let space = BoundedPageSpace::<1, 16>::new(ram_span, 8);

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_page_number(32);

        let mut stack = OwnershipGuardedPlatform::new(
            space,
            CheckedMmuPlatform::<_, 16>::new(AsidCompensatedPlatform::new(&mut sim)),
        );

        // 1. Allocate Exclusive frame to dom1 and map ReadWrite:
        let frame = stack.allocate_exclusive(dom1).unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 2. Zero-copy move from dom1 -> dom2 requires unmapping from dom1 first:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .transition(
                frame,
                OwnershipTransition::Move {
                    from: dom1,
                    to: dom2,
                },
            )
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadWrite,
            })
            .unwrap();

        // 3. Freeze in dom2 and share read-only into dom1 simultaneously:
        stack
            .transition(frame, OwnershipTransition::Freeze { owner: dom2 })
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom2,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();
        stack
            .transition(frame, OwnershipTransition::ShareFrozen)
            .unwrap();
        stack
            .apply(KernelIntent::MapPage {
                domain: dom1,
                page: vpage,
                frame,
                access: PageAccess::ReadOnly,
            })
            .unwrap();

        // 4. Unmap and release both reader holds:
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom1,
                page: vpage,
            })
            .unwrap();
        stack
            .apply(KernelIntent::UnmapPage {
                domain: dom2,
                page: vpage,
            })
            .unwrap();
        assert!(matches!(
            stack.release_frame(frame, dom1),
            Ok(FrameDisposition::Retained { .. })
        ));
        assert_eq!(
            stack.release_frame(frame, dom2),
            Ok(FrameDisposition::ReclaimedFrozen)
        );
    }

    #[test]
    fn linux_sim_periodic_timer_drives_kernel_monotonic_clock() {
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let mut sim = LinuxSimPlatform::new();

        // Disarmed by default -> IdleWake:
        assert_eq!(sim.next_event(), KernelEvent::IdleWake);

        let mut boot_log = FakeConsole::<512>::new();
        let mut live = Microkernel::new(PeriodicTimerPlatform::new(
            ten_ms,
            AsidCompensatedPlatform::new(&mut sim),
        ))
        .boot(&mut boot_log);

        for _ in 0..4 {
            live.step();
        }
        assert_eq!(live.uptime_ns(), 40_000_000);
    }

    #[test]
    fn linux_sim_preemptive_schedule_switches_domains_compensates_tlb_and_contains_faults() {
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let fifty_ms = TimerQuantum::from_millis(50).unwrap();
        let mut sim = LinuxSimPlatform::new();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        sim.enqueue_domain_trap(
            dom2,
            KernelEvent::PageFault(PageFaultRecord::new(
                0x0,
                AccessAttempt::Write,
                FaultKind::Unmapped,
            )),
        );

        let mut reaction =
            ScheduledReaction::new(RoundRobinSchedule::<4>::new(), CoreReaction::new());
        let spec1 = ProcessSpec::new(
            TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
            ProcessQuota::new(
                ten_ms,
                CpuQuota::new(ten_ms, fifty_ms).unwrap(),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
        );
        let spec2 = ProcessSpec::new(
            TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
            ProcessQuota::new(
                ten_ms,
                CpuQuota::unbounded(fifty_ms),
                RamQuota::from_pages(4).unwrap(),
            )
            .unwrap(),
        );

        let mut boot_log = FakeConsole::<512>::new();
        {
            let mut platform =
                PeriodicTimerPlatform::new(ten_ms, AsidCompensatedPlatform::new(&mut sim));
            reaction.spawn_on(spec1, &mut platform).unwrap();
            reaction.spawn_on(spec2, &mut platform).unwrap();

            let mut live = Microkernel::with_reaction(platform, reaction).boot(&mut boot_log);
            // Note: Microkernel::boot activated DomainId::KERNEL, then first 10ms tick throttles dom1 -> switches to dom2:
            live.step();
            // Next step runs dom2's queued PageFault -> retires dom2 -> drops to KERNEL (since dom1 is still throttled!):
            live.step();
        }

        assert_eq!(sim.active_domain(), DomainId::KERNEL);
        assert!(sim.tlb_flushes() >= 2);

        // Attempting to re-spawn still-alive dom1 on the same ContextBank is blocked by SafeContextBank:
        let ram_span = FrameSpan::new(FrameAddress::from_aligned(0x5000_0000).unwrap(), 4);
        let space = BoundedPageSpace::<1, 4>::new(ram_span, 4);
        let mut proc_space = SafeProcessSpace::new(
            64,
            4,
            ProcessTable::<_, _, 4, 4>::new(RoundRobinSchedule::<4>::new(), space),
        );
        assert_eq!(
            proc_space.spawn(
                ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec1),
                &mut sim
            ),
            Err(ProcessFault::Platform(PlatformFault::Context(
                ContextFault::AlreadySpawned
            )))
        );

        // Spawning fresh dom3 allocates, maps, and cleanly tears down on termination:
        let dom3 = DomainId::new(3);
        let spec3 = ProcessSpec::new(
            TaskBootstrap::new(dom3, 0x40_0000, 0x40_2000, 3).unwrap(),
            spec1.quota(),
        );
        let vpage = VirtualPage::from_aligned(0x0080_0000).unwrap();
        proc_space
            .spawn(
                ProcessBlueprint::new(SandboxProfile::APPLICATION, 4, spec3),
                &mut sim,
            )
            .unwrap();
        proc_space
            .apply_memory(
                dom3,
                ProcessMemoryOp::AllocateAndMap {
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap();
        assert!(sim.mapping_at(dom3, vpage).is_some());
        proc_space
            .advance(
                ProcessStep::Transition {
                    domain: dom3,
                    action: TaskTransition::Terminate(ExitReason::Normal(0)),
                },
                &mut sim,
            )
            .unwrap();
        assert!(sim.mapping_at(dom3, vpage).is_none());
    }

    #[test]
    fn linux_sim_unified_ipc_routes_six_word_rpc_and_unmaps_moved_page_from_sender() {
        use badger_core::{
            CapSlot, CapTransfer, Capability, ChannelCap, ChannelRights, CoreReaction, EndpointId,
            FakeProcessSpace, IpcReaction, IpcVerb, ProcessCapOp, ProcessCapOutcome,
            ProcessMemoryOutcome, Reaction, RendezvousEndpointBank, SafeEndpointBank,
            SyscallPayload,
        };

        let mut sim = LinuxSimPlatform::new();
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let fifty_ms = TimerQuantum::from_millis(50).unwrap();
        let quota = ProcessQuota::new(
            ten_ms,
            CpuQuota::unbounded(fifty_ms),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7000_0000).unwrap(), 4);
        let processes = SafeProcessSpace::new(16, 4, FakeProcessSpace::<4, 8, 4>::new(span));
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let mut ipc = IpcReaction::new(processes, endpoints, CoreReaction::new());

        let ep = EndpointId::new(1);
        let epoch = ipc.open_endpoint(ep).unwrap();

        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let vpage = VirtualPage::from_aligned(0x0090_0000).unwrap();

        ipc.spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(dom1, 0x40_0000, 0x40_2000, 1).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();
        ipc.spawn(
            ProcessBlueprint::new(
                SandboxProfile::APPLICATION,
                8,
                ProcessSpec::new(
                    TaskBootstrap::new(dom2, 0x40_0000, 0x40_2000, 2).unwrap(),
                    quota,
                ),
            ),
            &mut sim,
        )
        .unwrap();

        let ProcessCapOutcome::Granted(ch1) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };
        let ProcessCapOutcome::Granted(ch2) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom2,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted");
        };

        let ProcessMemoryOutcome::Allocated(env_page) = ipc
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert!(sim.mapping_at(dom1, vpage).is_some());

        // Enqueue dom1's Call + Move(env_page) and dom2's Receive into LinuxSimPlatform's per-domain trap queues:
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Call,
                ch1,
                [1, 2, 3, 4, 5, 6],
                CapTransfer::Move(env_page.slot()),
            )),
        );
        sim.enqueue_domain_trap(
            dom2,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::Receive,
                ch2,
                [0; 6],
                CapTransfer::None,
            )),
        );

        // Step 1: dom1 calls -> blocks and activates dom2:
        let ev1 = sim.next_event();
        ipc.react(ev1, &mut sim);
        assert_eq!(sim.active_domain(), dom2);

        // Step 2: dom2 receives -> unmaps dom1's page automatically and delivers slot 1 to dom2!
        let ev2 = sim.next_event();
        ipc.react(ev2, &mut sim);
        assert!(
            sim.mapping_at(dom1, vpage).is_none(),
            "LinuxSimPlatform confirmed sender's moved page was unmapped"
        );
        ipc.apply_memory(
            dom2,
            ProcessMemoryOp::MapSlot {
                slot: CapSlot::new(1),
                vpage,
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap();
        assert!(sim.mapping_at(dom2, vpage).is_some());
    }

    #[test]
    fn badger_abi_wire_frame_and_envelope_pool_match_badger_core_ipc_abi_bit_for_bit() {
        use badger_abi::{
            ChannelHandle, EnvelopePool, ExclusivePage, FakeGate, FrozenEnvelope, IpcMessage,
            PageCourier, SafeGate, WireFrame,
        };
        use badger_core::{CapSlot, CapTransfer, IpcControl, IpcStatus, IpcVerb, SyscallPayload};

        fn decode_wire_to_core(frame: WireFrame) -> SyscallPayload {
            let x6 = frame.control_reg();
            let x7 = frame.slots_reg();
            let transfer_slot = CapSlot::new((x7 & 0xffff) as u16);
            let channel_slot = CapSlot::new(((x7 >> 16) & 0xffff) as u16);
            let transfer = match x6 & 0x3 {
                1 => CapTransfer::Move(transfer_slot),
                2 => CapTransfer::Freeze(transfer_slot),
                _ => CapTransfer::None,
            };
            let verb = IpcVerb::from_abi_byte(((x6 >> 8) & 0xff) as u8);
            let status = IpcStatus::from_abi_byte(((x6 >> 16) & 0xff) as u8);
            SyscallPayload::with_control(
                *frame.words(),
                IpcControl::new(verb, status, channel_slot, transfer),
            )
        }

        // Exhaustively verify all 14 IpcVerb and 6 IpcStatus wire encodings match badger-core:
        for (abi_verb, core_verb) in [
            (badger_abi::IpcVerb::Raw, IpcVerb::Raw),
            (badger_abi::IpcVerb::Send, IpcVerb::Send),
            (badger_abi::IpcVerb::Receive, IpcVerb::Receive),
            (badger_abi::IpcVerb::Call, IpcVerb::Call),
            (badger_abi::IpcVerb::TrySend, IpcVerb::TrySend),
            (badger_abi::IpcVerb::TryReceive, IpcVerb::TryReceive),
            (badger_abi::IpcVerb::Reply, IpcVerb::Reply),
            (badger_abi::IpcVerb::MapMmio, IpcVerb::MapMmio),
            (badger_abi::IpcVerb::IrqWait, IpcVerb::IrqWait),
            (badger_abi::IpcVerb::IrqAck, IpcVerb::IrqAck),
            (badger_abi::IpcVerb::DmaSubmit, IpcVerb::DmaSubmit),
            (badger_abi::IpcVerb::DmaComplete, IpcVerb::DmaComplete),
            (badger_abi::IpcVerb::IommuMap, IpcVerb::IommuMap),
            (badger_abi::IpcVerb::IommuUnmap, IpcVerb::IommuUnmap),
        ] {
            assert_eq!(abi_verb.to_abi_byte(), core_verb.to_abi_byte());
        }
        for (abi_status, core_status) in [
            (badger_abi::IpcStatus::Delivered, IpcStatus::Delivered),
            (badger_abi::IpcStatus::WouldBlock, IpcStatus::WouldBlock),
            (
                badger_abi::IpcStatus::InvalidCapability,
                IpcStatus::InvalidCapability,
            ),
            (
                badger_abi::IpcStatus::EndpointClosed,
                IpcStatus::EndpointClosed,
            ),
            (
                badger_abi::IpcStatus::TransferRejected,
                IpcStatus::TransferRejected,
            ),
            (badger_abi::IpcStatus::InvalidVerb, IpcStatus::InvalidVerb),
        ] {
            assert_eq!(abi_status.to_abi_byte(), core_status.to_abi_byte());
        }

        // Compose a batched 4 KiB envelope page from a reusable EnvelopePool:
        let mut pool = EnvelopePool::<2>::new();
        let mut lease = pool.acquire().unwrap();
        {
            let mut env = pool.envelope_mut(&mut lease).unwrap();
            env.begin_batch(0x4242);
            env.push_record(b"ping").unwrap();
            env.push_record(b"pong").unwrap();
        }
        let frozen_env = FrozenEnvelope::parse(pool.buffer(&lease).unwrap()).unwrap();
        assert_eq!(frozen_env.tag(), 0x4242);
        assert_eq!(frozen_env.record_count(), 2);

        // Send Call + Move through badger-abi PageCourier + SafeGate and verify exact badger-core decode:
        let mut fk = FakeGate::<2>::empty();
        fk.enqueue(WireFrame::delivery(
            [0xdead, 0xbeef, 0, 0, 0, 0],
            badger_abi::CapTransfer::Freeze(badger_abi::CapSlot::new(5)),
        ));

        let mut courier = PageCourier::open(ChannelHandle::from_index(3), SafeGate::new(&mut fk));
        let reply = courier
            .call_moving(
                [0x4242, frozen_env.used_bytes() as u64, 0, 0, 0, 0],
                ExclusivePage::from_index(9),
            )
            .unwrap();
        assert_eq!(reply.words()[0], 0xdead);
        assert_eq!(
            reply.frozen_page().unwrap().slot(),
            badger_abi::CapSlot::new(5)
        );

        let outbound = fk.recorded(0).unwrap();
        let decoded = decode_wire_to_core(outbound);
        assert_eq!(decoded.control().verb(), IpcVerb::Call);
        assert_eq!(decoded.control().status(), IpcStatus::Delivered);
        assert_eq!(decoded.control().channel(), CapSlot::new(3));
        assert_eq!(decoded.transfer(), CapTransfer::Move(CapSlot::new(9)));
        assert_eq!(decoded.words()[0], 0x4242);
        assert_eq!(decoded.words()[1], frozen_env.used_bytes() as u64);

        // Verify IpcMessage words_only round-trip too:
        let msg = IpcMessage::words_only([1, 2, 3, 4, 5, 6]);
        assert_eq!(msg.words(), &[1, 2, 3, 4, 5, 6]);
        pool.release(lease).unwrap();
        assert_eq!(pool.available(), 2);
    }

    #[test]
    fn linux_sim_driver_reaction_maps_mmio_delivers_irq_and_unmaps_on_crash() {
        use badger_core::{
            CapSlot, CapTransfer, Capability, ContiguousFramePool, CoreReaction, CpuQuota,
            DomainId, DriverReaction, FrameAddress, FrameSpan, IpcVerb, IrqLine, KernelEvent,
            MmioCap, OwnedPageSpace, PageAccess, PageFaultRecord, ProcessBlueprint, ProcessCapOp,
            ProcessCapOutcome, ProcessQuota, ProcessSpec, ProcessTable, QuantumWindow, RamQuota,
            Reaction, RendezvousEndpointBank, RoundRobinSchedule, SafeEndpointBank, SafeIrqLines,
            SafeProcessSpace, SafeSchedule, SandboxProfile, SyscallPayload, TableIrqLines,
            TaskBootstrap, TimerQuantum, VirtualPage,
        };

        let mut sim = LinuxSimPlatform::new();

        let frames = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4200_0000).unwrap(),
            16,
        ));
        let window = QuantumWindow::new(
            TimerQuantum::from_micros(50).unwrap(),
            TimerQuantum::from_millis(50).unwrap(),
        )
        .unwrap();
        let sched = SafeSchedule::new(
            8,
            4,
            window,
            TimerQuantum::from_millis(2).unwrap(),
            RoundRobinSchedule::<4>::new(),
        );
        let procs = SafeProcessSpace::new(
            8,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(sched, OwnedPageSpace::<_, 16>::new(frames)),
        );
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let irqs = SafeIrqLines::new(1020, 4, TableIrqLines::<4>::new());
        let mut driver = DriverReaction::new(procs, endpoints, irqs, CoreReaction::new());

        let dom1 = DomainId::new(1);
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(1).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(2).unwrap(),
                TimerQuantum::from_millis(10).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::MMIO_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(dom1, 0x0040_0000, 0x0050_1000, 0).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();

        let pl011_frame = FrameAddress::from_aligned(0x0900_0000).unwrap();
        let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
        let ProcessCapOutcome::Granted(mmio_slot) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Mmio(MmioCap::new(FrameSpan::new(pl011_frame, 1)).unwrap()),
                },
                &mut sim,
            )
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(mmio_slot, CapSlot::new(0));
        assert_eq!(
            driver
                .bind_driver_irq(dom1, IrqLine::new(33), &mut sim)
                .unwrap(),
            CapSlot::new(1)
        );

        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::MapMmio,
                CapSlot::new(0),
                [0, 0x0070_0000, 0, 0, 0, 0],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqWait,
                CapSlot::new(1),
                [0; 6],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::Syscall(SyscallPayload::ipc_request(
                IpcVerb::IrqAck,
                CapSlot::new(1),
                [0; 6],
                CapTransfer::None,
            )),
        );
        sim.enqueue_domain_trap(
            dom1,
            KernelEvent::PageFault(PageFaultRecord::new(
                0xbad0_0000,
                badger_core::AccessAttempt::Write,
                badger_core::FaultKind::Unmapped,
            )),
        );

        // 1. MapMmio installs DeviceMmio mapping into LinuxSimPlatform
        let ev1 = sim.next_event();
        driver.react(ev1, &mut sim);
        assert_eq!(
            sim.mapping_at(dom1, mmio_vpage),
            Some((pl011_frame, PageAccess::DeviceMmio))
        );

        // 2. IrqWait parks driver -> 3. SPI 33 wakes driver -> 4. IrqAck rearms
        let ev2 = sim.next_event();
        driver.react(ev2, &mut sim);
        assert_eq!(driver.active_domain(), DomainId::KERNEL);

        driver.react(KernelEvent::Interrupt(IrqLine::new(33)), &mut sim);
        assert_eq!(driver.active_domain(), dom1);

        let ev4 = sim.next_event();
        driver.react(ev4, &mut sim);
        assert_eq!(driver.active_domain(), dom1);

        // 5. Driver crash unmaps MMIO page cleanly from LinuxSimPlatform
        let ev5 = sim.next_event();
        driver.react(ev5, &mut sim);
        assert!(sim.mapping_at(dom1, mmio_vpage).is_none());
        assert_eq!(driver.active_domain(), DomainId::KERNEL);
    }

    #[test]
    fn linux_sim_fdt_board_discovery_feeds_usable_ram_and_mmio_cap_bounds() {
        use badger_core::{
            BoardInventory, BoardLabel, BoundedDeviceTree, DeviceKind, DeviceTree, FakeDeviceTree,
            IrqLine, MmioCap, PeripheralEntry, PeripheralList, PhysicalSpan,
            ReservedBlobDeviceTree, SpanList,
        };

        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap())
            .unwrap();
        let mut peripherals = PeripheralList::new();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::Pl011Uart,
                PhysicalSpan::new(0x0900_0000, 0x1000),
                None,
                Some(IrqLine::new(33)),
            ))
            .unwrap();
        let inventory = BoardInventory::new(
            BoardLabel::from_str_truncating("linux,dummy-virt"),
            4,
            ram,
            SpanList::new(),
            peripherals,
        );

        let dtb_span = PhysicalSpan::new(0x4000_0000, 0x2000).unwrap();
        let tree = ReservedBlobDeviceTree::new(
            dtb_span,
            BoundedDeviceTree::new(64 * 1024 * 1024, FakeDeviceTree::yielding(inventory)),
        );
        let board = tree.discover().expect("decorated DeviceTree must succeed");
        assert!(!board.is_ram_usable(PhysicalSpan::new(0x4000_0000, 0x1000).unwrap()));
        assert!(board.is_ram_usable(PhysicalSpan::new(0x4020_0000, 0x10000).unwrap()));

        let uart = board.first_device(DeviceKind::Pl011Uart).unwrap();
        let uart_frames = uart.mmio().unwrap().to_frame_span().unwrap();
        assert_eq!(uart_frames.count(), 1);
        assert!(MmioCap::new(uart_frames).is_some());
        assert_eq!(uart.irq(), Some(IrqLine::new(33)));
    }

    #[test]
    fn linux_sim_dma_driver_typestate_ring_respects_dma_cap_and_non_coherent_cache() {
        use core::num::NonZeroU16;

        use badger_abi::{CapSlot as AbiCapSlot, DmaHandle, ExclusivePage};
        use badger_core::{
            ArrayCapTable, CapRequirement, CapTable, Capability, DmaCap, DmaStreamId, SafeCapTable,
            SandboxProfile,
        };
        use badger_dma::{
            CacheAction, CacheEvent, CoherentDma, DeviceResetProof, DmaAddress, DmaBuf,
            DmaDirection, DmaPage, DmaRange, DmaRing, FakeCache, FakeDma, RingOccupancy, SafeDma,
        };

        // Kernel grants an attenuated DmaCap (stream 0, max 2 pages) to a DMA driver sandbox:
        let mut caps = SafeCapTable::new(
            SandboxProfile::DMA_DRIVER,
            8,
            16,
            ArrayCapTable::<16>::new(),
        );
        let dma_cap = DmaCap::new(DmaStreamId::new(0), NonZeroU16::new(2).unwrap());
        let core_dma_slot = caps.grant(Capability::Dma(dma_cap)).unwrap();
        assert!(caps
            .resolve(core_dma_slot)
            .unwrap()
            .satisfies(CapRequirement::SubmitDma {
                stream: DmaStreamId::new(0),
                pages: NonZeroU16::new(1).unwrap(),
            })
            .is_ok());

        // User-space #![forbid(unsafe_code)] driver constructs a 4 KiB page-aligned typestate ring:
        let dma_handle = DmaHandle::new(AbiCapSlot::new(core_dma_slot.index()));
        let mut ring = DmaRing::<DmaPage, 2>::new(dma_handle);
        let mut channel = CoherentDma::<_, _, 4>::new(
            SafeDma::new(FakeDma::<4>::with_latency(1)),
            FakeCache::<8>::new(),
        );

        let slot0 = ring
            .insert_ready(DmaBuf::new(
                DmaPage::zeroed(),
                ExclusivePage::from_index(1),
                DmaAddress::new(0x4020_0000),
            ))
            .unwrap();
        let slot1 = ring
            .insert_ready(DmaBuf::new(
                DmaPage::zeroed(),
                ExclusivePage::from_index(2),
                DmaAddress::new(0x4020_1000),
            ))
            .unwrap();

        let mut tx = ring.take_slot(slot0).unwrap();
        let tx_range = tx.write_from(0, b"badger-virtio-blk-sector").unwrap();
        ring.put_ready(slot0, tx).unwrap();

        let _t0 = ring
            .submit_slot(slot0, &mut channel, tx_range, DmaDirection::ToDevice)
            .unwrap();
        let _t1 = ring
            .submit_slot(
                slot1,
                &mut channel,
                DmaRange::full(512),
                DmaDirection::FromDevice,
            )
            .unwrap();
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 0, 2, 0));

        // First poll ticks both Pending; next two complete slot0 and slot1:
        assert_eq!(ring.poll_any(&mut channel).unwrap(), None);
        let c0 = ring.poll_any(&mut channel).unwrap().unwrap();
        let c1 = ring.poll_any(&mut channel).unwrap().unwrap();
        assert_eq!(c0.bytes_transferred(), 24);
        assert_eq!(c1.bytes_transferred(), 512);

        // Non-coherent cache maintenance cleaned slot0 before submit, clean+invalidated slot1
        // before FromDevice submit, and invalidated slot1 on completion:
        assert_eq!(channel.cache().len(), 3);
        assert_eq!(
            channel.cache().get(0),
            Some(CacheEvent::new(
                CacheAction::Clean,
                DmaAddress::new(0x4020_0000),
                24
            ))
        );
        assert_eq!(
            channel.cache().get(1),
            Some(CacheEvent::new(
                CacheAction::CleanAndInvalidate,
                DmaAddress::new(0x4020_1000),
                512
            ))
        );
        assert_eq!(
            channel.cache().get(2),
            Some(CacheEvent::new(
                CacheAction::Invalidate,
                DmaAddress::new(0x4020_1000),
                512
            ))
        );

        // Simulate device fault -> abort in-flight transfer into quarantine and recover via reset proof:
        let _t2 = ring
            .submit_slot(
                slot0,
                &mut channel,
                DmaRange::full(64),
                DmaDirection::Bidirectional,
            )
            .unwrap();
        assert_eq!(ring.abort_all(&mut channel).unwrap(), 1);
        assert_eq!(ring.occupancy().quarantined(), 1);
        let proof = DeviceResetProof::new(dma_handle, 1);
        assert_eq!(ring.reclaim_quarantined(&proof), 1);
        assert_eq!(ring.occupancy(), RingOccupancy::new(2, 2, 0, 0));
    }

    #[test]
    fn linux_sim_driver_crash_quarantines_dma_frames_and_emits_quiesce_intent() {
        use core::num::{NonZeroU16, NonZeroU64};

        use badger_core::{
            CapFault, Capability, ContiguousFramePool, DmaCap, DmaGuardedPageSpace, DriverReaction,
            FrameFault, MemoryFault, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome, ProcessDma,
            ProcessMemoryOutcome, QuarantineFault, Reaction, RendezvousEndpointBank,
            SafeDmaQuarantine, SafeEndpointBank, SafeIrqLines, StreamResetProof,
            TableDmaQuarantine, TableIrqLines,
        };

        let mut sim = LinuxSimPlatform::new();
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(5).unwrap(),
                TimerQuantum::from_millis(20).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        // Tight 3-frame RAM pool: 1 normal driver frame, 1 DMA-active frame, 1 spare frame.
        let span = FrameSpan::new(FrameAddress::from_aligned(0x7400_0000).unwrap(), 3);
        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 4>::new(ContiguousFramePool::<1>::new(span)),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );
        let processes = SafeProcessSpace::new(
            16,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let irqs = SafeIrqLines::new(64, 8, TableIrqLines::<8>::new());
        let mut driver = DriverReaction::new(processes, endpoints, irqs, CoreReaction::new());

        let drv = DomainId::new(1);
        let app = DomainId::new(2);
        let drv_v2 = DomainId::new(3);
        let stream = DmaStreamId::new(0);
        let dma_irq = IrqLine::new(40);

        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(app, 0x50_0000, 0x50_2000, 2).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();

        let _irq_slot = driver.bind_driver_irq(drv, dma_irq, &mut sim).unwrap();
        let ProcessCapOutcome::Granted(dma_slot) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };

        let v_norm = VirtualPage::from_aligned(0x0080_0000).unwrap();
        let v_dma = VirtualPage::from_aligned(0x0080_1000).unwrap();
        let ProcessMemoryOutcome::Allocated(norm_alloc) = driver
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v_norm,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated normal page");
        };
        let ProcessMemoryOutcome::Allocated(dma_alloc) = driver
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: v_dma,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated DMA page");
        };

        // Pin dma_alloc for active hardware DMA:
        assert_eq!(
            driver.pin_dma_page(drv, dma_slot, dma_alloc.slot()),
            Ok(dma_alloc.frame())
        );

        // Simulate `panic = "abort"` crash (synchronous page fault) in DMA driver while DMA is in flight:
        driver.react(
            KernelEvent::PageFault(PageFaultRecord::new(
                0xdead_beef,
                AccessAttempt::Write,
                FaultKind::PrivilegeViolation,
            )),
            &mut sim,
        );

        // 1. Driver was contained, switched to innocent app, and Platform was ordered to QuiesceDma(stream):
        assert_eq!(driver.active_domain(), app);
        assert_eq!(sim.active_domain(), app);
        assert!(sim.mapping_at(drv, v_norm).is_none());
        assert!(sim.mapping_at(drv, v_dma).is_none());
        assert_eq!(sim.quiesced_dma_streams(), &[stream]);

        // 2. Bystander app can allocate the normal recycled frame + spare frame, NEVER the quarantined DMA frame:
        let app_v0 = VirtualPage::from_aligned(0x0090_0000).unwrap();
        let app_v1 = VirtualPage::from_aligned(0x0090_1000).unwrap();
        let app_v2 = VirtualPage::from_aligned(0x0090_2000).unwrap();
        let ProcessMemoryOutcome::Allocated(a0) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v0,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessMemoryOutcome::Allocated(a1) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v1,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert_ne!(a0.frame(), dma_alloc.frame());
        assert_ne!(a1.frame(), dma_alloc.frame());
        assert_eq!(a0.frame(), norm_alloc.frame());
        assert_eq!(
            driver.apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v2,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            ),
            Err(ProcessFault::Capability(CapFault::Memory(
                MemoryFault::Pool(FrameFault::Exhausted)
            )))
        );

        // 3. Recovery path A: restarted driver v2 rebinds the quarantined DMA frame directly:
        driver
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv_v2, 0x60_0000, 0x60_2000, 3).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(dma_slot_v2) = driver
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv_v2,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };
        let rebound = driver.rebind_dma_stream(drv_v2, dma_slot_v2).unwrap();
        assert_eq!(rebound.frames(), &[dma_alloc.frame()]);

        // 4. Recovery path B: drv_v2 terminates -> frame re-quarantines -> reset proof recycles it to pool!
        driver
            .terminate_process(drv_v2, ExitReason::Killed, &mut sim)
            .unwrap();
        assert_eq!(sim.quiesced_dma_streams(), &[stream, stream]);
        let proof = StreamResetProof::new(stream, NonZeroU64::new(1).unwrap());
        let reclaimed = driver.reclaim_dma_stream(proof).unwrap();
        assert_eq!(reclaimed.frames(), &[dma_alloc.frame()]);
        assert_eq!(
            driver.reclaim_dma_stream(proof),
            Err(ProcessFault::Quarantine(QuarantineFault::StaleResetProof))
        );

        // Now app can finally allocate the reset-verified physical frame:
        let ProcessMemoryOutcome::Allocated(a2) = driver
            .apply_memory(
                app,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: app_v2,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        assert_eq!(a2.frame(), dma_alloc.frame());
    }

    #[test]
    fn linux_sim_controlled_soc_dma_validates_dma_cap_batches_transfers_and_blocks_foreign_pages() {
        use core::num::NonZeroU16;

        use badger_core::{
            CapFault, CapSlot, Capability, ContiguousFramePool, DmaByteRange, DmaCap,
            DmaControlFault, DmaDirection, DmaGuardedPageSpace, DmaPortal, OwnedPageSpace,
            ProcessCapOp, ProcessCapOutcome, ProcessMemoryOutcome, QuarantineFault,
            SafeDmaQuarantine, SocDmaBatch, SocDmaRequest, TableDmaMapLedger, TableDmaQuarantine,
        };

        let mut sim = LinuxSimPlatform::new();
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(5).unwrap(),
                TimerQuantum::from_millis(20).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7500_0000).unwrap(), 6);
        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );
        let mut processes = SafeProcessSpace::new(
            16,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let mut ledger = TableDmaMapLedger::<8>::new();

        let drv = DomainId::new(1);
        let bystander = DomainId::new(2);
        let stream = DmaStreamId::new(1);
        let periph_fifo = 0x3f20_1000u64;

        processes
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        processes
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(bystander, 0x50_0000, 0x50_2000, 2).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();

        let ProcessCapOutcome::Granted(dma_slot) = processes
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };

        let mut alloc_rw = |dom: DomainId, vaddr: u64| {
            let ProcessMemoryOutcome::Allocated(alloc) = processes
                .apply_memory(
                    dom,
                    ProcessMemoryOp::AllocateAndMap {
                        vpage: VirtualPage::from_aligned(vaddr).unwrap(),
                        access: PageAccess::ReadWrite,
                    },
                    &mut sim,
                )
                .unwrap()
            else {
                panic!("expected Allocated");
            };
            alloc
        };

        let p0 = alloc_rw(drv, 0x0080_0000);
        let p1 = alloc_rw(drv, 0x0080_1000);
        let p2 = alloc_rw(drv, 0x0080_2000);
        let _foreign = alloc_rw(bystander, 0x0090_0000);

        // Freeze p2 so it is read-only and cannot be submitted as Exclusive DMA:
        processes
            .apply_memory(
                drv,
                ProcessMemoryOp::FreezeAndRemap {
                    slot: p2.slot(),
                    vpage: VirtualPage::from_aligned(0x0080_2000).unwrap(),
                    access: PageAccess::ReadOnly,
                },
                &mut sim,
            )
            .unwrap();

        let range = DmaByteRange::new(64, 512).unwrap();

        // 1. Bystander app without DmaCap cannot submit SoC DMA:
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).submit_soc_dma(
                bystander,
                SocDmaRequest::new(
                    CapSlot::new(0),
                    CapSlot::new(0),
                    range,
                    DmaDirection::ToDevice,
                    periph_fifo,
                ),
                &mut sim,
            ),
            Err(DmaControlFault::Process(ProcessFault::Capability(
                CapFault::WrongCapabilityKind
            )))
        );

        // 2. Driver cannot submit a Frozen page for SoC DMA:
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).submit_soc_dma(
                drv,
                SocDmaRequest::new(
                    dma_slot,
                    p2.slot(),
                    range,
                    DmaDirection::FromDevice,
                    periph_fifo,
                ),
                &mut sim,
            ),
            Err(DmaControlFault::Process(ProcessFault::Capability(
                CapFault::InsufficientRights
            )))
        );
        assert_eq!(sim.soc_dma_submitted(), 0);

        // 3. Batch exceeding DmaCap ceiling (2) fails transactionally with ZERO hardware submissions:
        let mut oversized_batch = SocDmaBatch::new();
        oversized_batch
            .push(SocDmaRequest::new(
                dma_slot,
                p0.slot(),
                range,
                DmaDirection::ToDevice,
                periph_fifo,
            ))
            .unwrap();
        oversized_batch
            .push(SocDmaRequest::new(
                dma_slot,
                p1.slot(),
                range,
                DmaDirection::ToDevice,
                periph_fifo,
            ))
            .unwrap();
        oversized_batch
            .push(SocDmaRequest::new(
                dma_slot,
                p2.slot(),
                range,
                DmaDirection::ToDevice,
                periph_fifo,
            ))
            .unwrap();
        assert!(DmaPortal::new(&mut processes, &mut ledger)
            .submit_soc_dma_batch(drv, &oversized_batch, &mut sim)
            .is_err());
        assert_eq!(sim.soc_dma_submitted(), 0);

        // 4. Valid 2-page SoC DMA batch pins both frames and programs exact physical addresses:
        let mut valid_batch = SocDmaBatch::new();
        valid_batch
            .push(SocDmaRequest::new(
                dma_slot,
                p0.slot(),
                range,
                DmaDirection::ToDevice,
                periph_fifo,
            ))
            .unwrap();
        valid_batch
            .push(SocDmaRequest::new(
                dma_slot,
                p1.slot(),
                DmaByteRange::whole_page(),
                DmaDirection::FromDevice,
                periph_fifo,
            ))
            .unwrap();
        let receipts = DmaPortal::new(&mut processes, &mut ledger)
            .submit_soc_dma_batch(drv, &valid_batch, &mut sim)
            .unwrap();
        assert_eq!(receipts.len(), 2);
        assert_eq!(sim.soc_dma_submitted(), 2);
        assert_eq!(
            sim.active_soc_dma(stream, p0.frame()).unwrap().phys_addr(),
            p0.frame().raw() + 64
        );
        assert_eq!(
            sim.active_soc_dma(stream, p1.frame()).unwrap().phys_addr(),
            p1.frame().raw()
        );

        // 5. Clean completion retires the engine descriptor and unpins p0; double-complete fails with NotPinned:
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).complete_soc_dma(
                drv,
                dma_slot,
                p0.slot(),
                &mut sim
            ),
            Ok(p0.frame())
        );
        assert!(sim.active_soc_dma(stream, p0.frame()).is_none());
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).complete_soc_dma(
                drv,
                dma_slot,
                p0.slot(),
                &mut sim
            ),
            Err(DmaControlFault::Process(ProcessFault::Quarantine(
                QuarantineFault::NotPinned
            )))
        );

        // 6. Crash while p1 is still in-flight quarantines p1 and quiesces stream in SoC DMA engine:
        processes
            .advance(
                ProcessStep::Transition {
                    domain: drv,
                    action: TaskTransition::Terminate(ExitReason::Fault(
                        FaultKind::PrivilegeViolation,
                    )),
                },
                &mut sim,
            )
            .unwrap();
        assert_eq!(sim.quiesced_dma_streams(), &[stream]);
        assert!(sim.active_soc_dma(stream, p1.frame()).is_none());
    }

    #[test]
    fn linux_sim_iommu_isolates_bus_master_driver_and_rejects_raw_map_on_iommu_less_boards() {
        use core::num::NonZeroU16;

        use badger_core::{
            Capability, ContiguousFramePool, DmaAccess, DmaCap, DmaControlFault,
            DmaGuardedPageSpace, DmaPortal, IommuMapRequest, OwnedPageSpace, ProcessCapOp,
            ProcessCapOutcome, ProcessMemoryOutcome, SafeDmaQuarantine, TableDmaMapLedger,
            TableDmaQuarantine,
        };

        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(5).unwrap(),
                TimerQuantum::from_millis(20).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7600_0000).unwrap(), 4);
        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );
        let mut processes = SafeProcessSpace::new(
            16,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let mut ledger = TableDmaMapLedger::<8>::new();

        let mut sim_no_iommu = LinuxSimPlatform::new();
        let mut sim_iommu = LinuxSimPlatform::with_iommu();

        let drv = DomainId::new(1);
        let stream = DmaStreamId::new(2);
        let iova0 = IoVirtualPage::from_aligned(0x0020_0000).unwrap();
        let iova1 = IoVirtualPage::from_aligned(0x0020_1000).unwrap();

        processes
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                        quota,
                    ),
                ),
                &mut sim_iommu,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(dma_slot) = processes
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim_iommu,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };
        let ProcessMemoryOutcome::Allocated(p0) = processes
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: VirtualPage::from_aligned(0x0080_0000).unwrap(),
                    access: PageAccess::ReadWrite,
                },
                &mut sim_iommu,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };
        let ProcessMemoryOutcome::Allocated(p1) = processes
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: VirtualPage::from_aligned(0x0080_1000).unwrap(),
                    access: PageAccess::ReadWrite,
                },
                &mut sim_iommu,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };

        // 1. On IOMMU-less board, raw IOMMU map is rejected with IommuAbsent (no silent downgrade):
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).map_iommu_page(
                drv,
                IommuMapRequest::new(dma_slot, p0.slot(), iova0, DmaAccess::DeviceReadWrite),
                &mut sim_no_iommu,
            ),
            Err(DmaControlFault::IommuAbsent)
        );

        // 2. On IOMMU-equipped board, owned Exclusive pages map cleanly into stream's device table:
        let mapped0 = DmaPortal::new(&mut processes, &mut ledger)
            .map_iommu_page(
                drv,
                IommuMapRequest::new(dma_slot, p0.slot(), iova0, DmaAccess::DeviceReadOnly),
                &mut sim_iommu,
            )
            .unwrap();
        assert_eq!(mapped0.frame(), p0.frame());
        assert_eq!(sim_iommu.iommu_mapping_at(stream, iova0), Some(mapped0));

        let mapped1 = DmaPortal::new(&mut processes, &mut ledger)
            .map_iommu_page(
                drv,
                IommuMapRequest::new(dma_slot, p1.slot(), iova1, DmaAccess::DeviceReadWrite),
                &mut sim_iommu,
            )
            .unwrap();
        assert_eq!(sim_iommu.iommu_mapping_at(stream, iova1), Some(mapped1));

        // 3. Clean unmap removes IOMMU entry, flushes IOTLB, and unpins p0:
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger).unmap_iommu_page(
                drv,
                dma_slot,
                p0.slot(),
                iova0,
                &mut sim_iommu
            ),
            Ok(p0.frame())
        );
        assert!(sim_iommu.iommu_mapping_at(stream, iova0).is_none());
        assert_eq!(sim_iommu.iotlb_flushes(), 1);

        // 4. Crash while p1 is still IOMMU-mapped purges the stream table, flushes IOTLB, and quarantines p1:
        processes
            .advance(
                ProcessStep::Transition {
                    domain: drv,
                    action: TaskTransition::Terminate(ExitReason::Fault(
                        FaultKind::PrivilegeViolation,
                    )),
                },
                &mut sim_iommu,
            )
            .unwrap();
        let purged = DmaPortal::new(&mut processes, &mut ledger)
            .purge_domain_iommu(drv, &mut sim_iommu)
            .unwrap();
        assert_eq!(purged.streams(), &[stream]);
        assert!(sim_iommu.iommu_mapping_at(stream, iova1).is_none());
        assert!(sim_iommu.iotlb_flushes() >= 2);
    }

    #[test]
    fn linux_sim_dma_portal_executes_unified_dma_and_iommu_syscalls() {
        use core::num::NonZeroU16;

        use badger_core::{
            Capability, ContiguousFramePool, DmaAccess, DmaCap, DmaDirection, DmaGuardedPageSpace,
            DmaPortal, IpcVerb, OwnedPageSpace, ProcessCapOp, ProcessCapOutcome,
            ProcessMemoryOutcome, SafeDmaQuarantine, ScheduleDecision, TableDmaMapLedger,
            TableDmaQuarantine,
        };

        let mut sim = LinuxSimPlatform::with_iommu();
        let quota = ProcessQuota::new(
            TimerQuantum::from_millis(2).unwrap(),
            CpuQuota::new(
                TimerQuantum::from_millis(5).unwrap(),
                TimerQuantum::from_millis(20).unwrap(),
            )
            .unwrap(),
            RamQuota::from_pages(4).unwrap(),
        )
        .unwrap();

        let span = FrameSpan::new(FrameAddress::from_aligned(0x7700_0000).unwrap(), 4);
        let page_space = DmaGuardedPageSpace::new(
            OwnedPageSpace::<_, 8>::new(ContiguousFramePool::<1>::new(span)),
            SafeDmaQuarantine::new(4, 8, TableDmaQuarantine::<8, 8>::new()),
        );
        let mut processes = SafeProcessSpace::new(
            16,
            4,
            ProcessTable::<_, _, 4, 8, 8>::new(RoundRobinSchedule::<4>::new(), page_space),
        );
        let mut ledger = TableDmaMapLedger::<8>::new();

        let drv = DomainId::new(1);
        let stream = DmaStreamId::new(3);
        let iova = IoVirtualPage::from_aligned(0x0030_0000).unwrap();

        processes
            .spawn(
                ProcessBlueprint::new(
                    SandboxProfile::DMA_DRIVER,
                    8,
                    ProcessSpec::new(
                        TaskBootstrap::new(drv, 0x40_0000, 0x40_2000, 1).unwrap(),
                        quota,
                    ),
                ),
                &mut sim,
            )
            .unwrap();
        let ProcessCapOutcome::Granted(dma_slot) = processes
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: drv,
                    cap: Capability::Dma(DmaCap::new(stream, NonZeroU16::new(2).unwrap())),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted DmaCap");
        };
        let ProcessMemoryOutcome::Allocated(page) = processes
            .apply_memory(
                drv,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: VirtualPage::from_aligned(0x0080_0000).unwrap(),
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated");
        };

        // 1. DmaSubmit + DmaComplete via unified SyscallPayload:
        let packed_range_dir =
            64u64 | (256u64 << 16) | (u64::from(DmaDirection::ToDevice.to_abi_byte()) << 32);
        let submit_req = SyscallPayload::ipc_request(
            IpcVerb::DmaSubmit,
            dma_slot,
            [
                u64::from(page.slot().index()),
                packed_range_dir,
                0x3f20_1000,
                0,
                0,
                0,
            ],
            CapTransfer::None,
        );
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger)
                .execute_dma_syscall(drv, submit_req, &mut sim)
                .unwrap(),
            Some(ScheduleDecision::Unchanged(drv))
        );
        assert_eq!(
            sim.active_soc_dma(stream, page.frame())
                .unwrap()
                .phys_addr(),
            page.frame().raw() + 64
        );

        let complete_req = SyscallPayload::ipc_request(
            IpcVerb::DmaComplete,
            dma_slot,
            [u64::from(page.slot().index()), 0, 0, 0, 0, 0],
            CapTransfer::None,
        );
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger)
                .execute_dma_syscall(drv, complete_req, &mut sim)
                .unwrap(),
            Some(ScheduleDecision::Unchanged(drv))
        );
        assert!(sim.active_soc_dma(stream, page.frame()).is_none());

        // 2. IommuMap + IommuUnmap via unified SyscallPayload:
        let map_req = SyscallPayload::ipc_request(
            IpcVerb::IommuMap,
            dma_slot,
            [
                u64::from(page.slot().index()),
                iova.raw(),
                u64::from(DmaAccess::DeviceReadWrite.to_abi_byte()),
                0,
                0,
                0,
            ],
            CapTransfer::None,
        );
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger)
                .execute_dma_syscall(drv, map_req, &mut sim)
                .unwrap(),
            Some(ScheduleDecision::Unchanged(drv))
        );
        assert_eq!(
            sim.iommu_mapping_at(stream, iova).unwrap().frame(),
            page.frame()
        );

        let unmap_req = SyscallPayload::ipc_request(
            IpcVerb::IommuUnmap,
            dma_slot,
            [u64::from(page.slot().index()), iova.raw(), 0, 0, 0, 0],
            CapTransfer::None,
        );
        assert_eq!(
            DmaPortal::new(&mut processes, &mut ledger)
                .execute_dma_syscall(drv, unmap_req, &mut sim)
                .unwrap(),
            Some(ScheduleDecision::Unchanged(drv))
        );
        assert!(sim.iommu_mapping_at(stream, iova).is_none());
        assert_eq!(sim.iotlb_flushes(), 1);
    }

    #[test]
    fn linux_sim_init_spawns_manifest_services_enforces_least_privilege_and_routes_ipc() {
        use badger_core::{
            BoardInventory, BoardLabel, BootManifest, BootSequence, CapFault, CapGrantSpec,
            CapSlot, ChannelRights, ContiguousFramePool, DeviceKind, EndpointBank, EndpointId,
            InitFault, IpcFault, IpcPortal, IpcVerb, OwnedPageSpace, PeripheralEntry,
            PeripheralList, PhysicalSpan, ProcessFault, ProcessMemoryOutcome,
            RendezvousEndpointBank, RootAuthority, SafeEndpointBank, SafeRootAuthority,
            ServiceLabel, ServiceManifest, SpanList, TableRootAuthority,
        };

        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x4000_0000, 0x0400_0000).unwrap())
            .unwrap();
        let mut peripherals = PeripheralList::new();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::Pl011Uart,
                PhysicalSpan::new(0x0900_0000, 0x1000),
                None,
                Some(IrqLine::new(33)),
            ))
            .unwrap();
        let inventory = BoardInventory::new(
            BoardLabel::from_str_truncating("linux-sim-virt"),
            2,
            ram,
            SpanList::new(),
            peripherals,
        );

        let manifest_text = r#"
            [service]
            name = "pl011-uart"
            role = "mmio-driver"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 8
            grant = "mmio:pl011:0"
            grant = "irq:pl011:0"

            [service]
            name = "ipc-server"
            role = "application"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 2000
            cpu_period_us = 10000
            ram_pages = 8
            cap_quota = 8
            grant = "channel:42:recv"
            grant = "timer:read:1000"

            [service]
            name = "ipc-client"
            role = "pure-app"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            grant = "channel:42:send"
        "#;

        let bundle = BootManifest::<4>::parse(manifest_text).expect("valid boot manifest");
        let mut sim = LinuxSimPlatform::new();
        let caps = sim.capabilities();
        let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4100_0000).unwrap(),
            32,
        ));
        let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
        let mut processes = ProcessTable::<
            RoundRobinSchedule<8>,
            OwnedPageSpace<ContiguousFramePool<1>, 32>,
            8,
            16,
        >::new(RoundRobinSchedule::<8>::new(), pages);

        let authority = SafeRootAuthority::new(4, TableRootAuthority::<4>::new(inventory, caps));
        let mut launcher = BootSequence::new(authority);
        let receipts = launcher
            .launch(&bundle, &mut processes, &mut sim)
            .expect("init launches boot manifest");
        assert_eq!(receipts.len(), 3);

        // 1. PL011 driver maps its FDT-resolved MMIO aperture; PureApp client cannot.
        let uart = receipts
            .find(ServiceLabel::new("pl011-uart").unwrap())
            .unwrap();
        let server = receipts
            .find(ServiceLabel::new("ipc-server").unwrap())
            .unwrap();
        let client = receipts
            .find(ServiceLabel::new("ipc-client").unwrap())
            .unwrap();

        let uart_mmio_slot = uart
            .slot_for(CapGrantSpec::DeviceMmio {
                kind: DeviceKind::Pl011Uart,
                index: 0,
            })
            .unwrap();
        let mmio_vpage = VirtualPage::from_aligned(0x0070_0000).unwrap();
        assert_eq!(
            processes
                .apply_memory(
                    uart.domain(),
                    ProcessMemoryOp::MapMmio {
                        slot: uart_mmio_slot,
                        frame_offset: 0,
                        vpage: mmio_vpage,
                    },
                    &mut sim,
                )
                .unwrap(),
            ProcessMemoryOutcome::Mapped(FrameAddress::from_aligned(0x0900_0000).unwrap())
        );
        assert_eq!(
            sim.mapping_at(uart.domain(), mmio_vpage),
            Some((
                FrameAddress::from_aligned(0x0900_0000).unwrap(),
                PageAccess::DeviceMmio
            ))
        );

        // PureApp client has no MmioCap (slot 0 is its ChannelCap).
        assert!(processes
            .apply_memory(
                client.domain(),
                ProcessMemoryOp::MapMmio {
                    slot: CapSlot::new(0),
                    frame_offset: 0,
                    vpage: mmio_vpage,
                },
                &mut sim,
            )
            .is_err());

        // 2. Live IPC exchange between init-spawned client (SendOnly) and server (ReceiveOnly).
        let server_ch = server
            .slot_for(CapGrantSpec::Channel {
                endpoint: EndpointId::new(42),
                rights: ChannelRights::ReceiveOnly,
            })
            .unwrap();
        let client_ch = client
            .slot_for(CapGrantSpec::Channel {
                endpoint: EndpointId::new(42),
                rights: ChannelRights::SendOnly,
            })
            .unwrap();
        let mut endpoints = SafeEndpointBank::new(64, 4, RendezvousEndpointBank::<4, 4>::new());
        endpoints.open_endpoint(EndpointId::new(42)).unwrap();
        let mut portal = IpcPortal::new(&mut processes, &mut endpoints);

        // Server posts blocking Receive.
        let recv_req =
            SyscallPayload::ipc_request(IpcVerb::Receive, server_ch, [0; 6], CapTransfer::None);
        portal
            .execute_syscall(server.domain(), recv_req, &mut sim)
            .expect("server blocks on receive");

        // Client sends 6-word payload on its least-privilege SendOnly channel.
        let send_req = SyscallPayload::ipc_request(
            IpcVerb::Send,
            client_ch,
            [0xbad6_e200, 1, 2, 3, 4, 5],
            CapTransfer::None,
        );
        portal
            .execute_syscall(client.domain(), send_req, &mut sim)
            .expect("client delivers message");

        // Client attempting Receive on its SendOnly channel is rejected with InsufficientRights.
        let bad_recv =
            SyscallPayload::ipc_request(IpcVerb::Receive, client_ch, [0; 6], CapTransfer::None);
        assert_eq!(
            portal.execute_syscall(client.domain(), bad_recv, &mut sim),
            Err(IpcFault::Process(ProcessFault::Capability(
                CapFault::InsufficientRights
            )))
        );

        // 3. Revoking pl011-uart unmaps its MMIO and frees hardware claim for restart; sealing blocks post-boot admits.
        let authority = launcher.inner_mut();
        authority
            .revoke(uart.domain(), &mut processes, &mut sim)
            .expect("revoke pl011-uart");
        assert_eq!(sim.mapping_at(uart.domain(), mmio_vpage), None);

        let restarted_uart = authority
            .admit(bundle.get(0).unwrap(), &mut processes, &mut sim)
            .expect("restarted pl011-uart reclaims hardware");
        assert_ne!(restarted_uart.domain(), uart.domain());

        authority.seal();
        let extra = ServiceManifest::parse(
            r#"
            [service]
            name = "late-app"
            role = "pure-app"
            entry = 0x400000
            stack = 0x501000
            cpu_budget_us = 1000
            cpu_period_us = 10000
            ram_pages = 4
            cap_quota = 4
            "#,
        )
        .unwrap();
        assert_eq!(
            authority.admit(&extra, &mut processes, &mut sim),
            Err(InitFault::AuthoritySealed)
        );
    }

    #[test]
    fn linux_sim_virtio_drivers_and_three_tier_netcap_enforced_from_manifest() {
        use badger_core::{
            BoardInventory, BoardLabel, BootManifest, BootSequence, CapGrantSpec,
            ContiguousFramePool, DeviceKind, FrameAddress, FrameSpan, IrqLine, OwnedPageSpace,
            PeripheralEntry, PeripheralList, PhysicalSpan, ProcessTable, RoundRobinSchedule,
            SafeRootAuthority, ServiceLabel, SpanList, TableRootAuthority,
        };
        use badger_virtio::{
            BlockDevice, BlockFault, BoundedBlock, FakeBlockDevice, FakeNetDevice, IpClass,
            Ipv4Addr, MacAddress, NetCap, NetCapDevice, NetDenyReason, NetDevice, NetFault,
            NetScope, ReadOnlyBlock, SectorId, ETHERTYPE_IPV4, SECTOR_SIZE,
        };

        let mut ram = SpanList::new();
        ram.push(PhysicalSpan::new(0x4000_0000, 0x0800_0000).unwrap())
            .unwrap();
        let mut peripherals = PeripheralList::new();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::VirtioMmio,
                PhysicalSpan::new(0x0a00_0000, 0x1000),
                None,
                Some(IrqLine::new(48)),
            ))
            .unwrap();
        peripherals
            .record(PeripheralEntry::new(
                DeviceKind::VirtioMmio,
                PhysicalSpan::new(0x0a00_1000, 0x1000),
                None,
                Some(IrqLine::new(49)),
            ))
            .unwrap();
        let inventory = BoardInventory::new(
            BoardLabel::from_str_truncating("linux,dummy-virt"),
            4,
            ram,
            SpanList::new(),
            peripherals,
        );

        let manifest = r#"
        [service]
        name = "virtio-blk"
        role = "mmio-driver"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 2000
        cpu_period_us = 10000
        ram_pages = 8
        cap_quota = 8
        grant = "mmio:virtio:0"
        grant = "irq:virtio:0"
        grant = "channel:10:rw"

        [service]
        name = "virtio-net"
        role = "mmio-driver"
        entry = 0x400000
        stack = 0x501000
        cpu_budget_us = 2000
        cpu_period_us = 10000
        ram_pages = 8
        cap_quota = 8
        grant = "mmio:virtio:1"
        grant = "irq:virtio:1"
        grant = "channel:11:rw"
        "#;
        let bundle = BootManifest::<4>::parse(manifest).unwrap();
        let mut sim = LinuxSimPlatform::new();
        let pool = ContiguousFramePool::<1>::new(FrameSpan::new(
            FrameAddress::from_aligned(0x4400_0000).unwrap(),
            32,
        ));
        let pages = OwnedPageSpace::<ContiguousFramePool<1>, 32>::new(pool);
        let mut processes = ProcessTable::<
            RoundRobinSchedule<8>,
            OwnedPageSpace<ContiguousFramePool<1>, 32>,
            8,
            16,
        >::new(RoundRobinSchedule::<8>::new(), pages);
        let authority = SafeRootAuthority::new(
            4,
            TableRootAuthority::<4>::new(inventory, sim.capabilities()),
        );
        let mut launcher = BootSequence::new(authority);
        let receipts = launcher
            .launch(&bundle, &mut processes, &mut sim)
            .expect("virtio drivers should launch cleanly");
        assert_eq!(receipts.len(), 2);

        let blk_receipt = receipts
            .find(ServiceLabel::new("virtio-blk").unwrap())
            .unwrap();
        assert!(blk_receipt
            .slot_for(CapGrantSpec::DeviceMmio {
                kind: DeviceKind::VirtioMmio,
                index: 0,
            })
            .is_some());
        let net_receipt = receipts
            .find(ServiceLabel::new("virtio-net").unwrap())
            .unwrap();
        assert!(net_receipt
            .slot_for(CapGrantSpec::DeviceMmio {
                kind: DeviceKind::VirtioMmio,
                index: 1,
            })
            .is_some());

        // Exercise bounded + read-only block confinement
        let mut blk = BoundedBlock::new(FakeBlockDevice::<32>::new(), 8, 4);
        let mut sector = [0_u8; SECTOR_SIZE];
        sector[..8].copy_from_slice(b"STORE-OK");
        blk.write_sector(SectorId::new(0), &sector).unwrap();
        let mut ro = ReadOnlyBlock::new(blk);
        assert_eq!(
            ro.write_sector(SectorId::new(0), &sector),
            Err(BlockFault::ReadOnly)
        );

        // Exercise 3-tier NetCap (Offline / LAN-Only / Internet-Only)
        let make_ipv4 = |src: Ipv4Addr, dst: Ipv4Addr| {
            let mut f = [0_u8; 34];
            f[12] = (ETHERTYPE_IPV4 >> 8) as u8;
            f[13] = ETHERTYPE_IPV4 as u8;
            f[14] = 0x45;
            f[26..30].copy_from_slice(&src.octets());
            f[30..34].copy_from_slice(&dst.octets());
            f
        };
        let lan_pkt = make_ipv4(Ipv4Addr::new(192, 168, 1, 5), Ipv4Addr::new(192, 168, 1, 1));
        let web_pkt = make_ipv4(Ipv4Addr::new(10, 0, 2, 15), Ipv4Addr::new(1, 1, 1, 1));
        let mac = MacAddress::new([0x52, 0x54, 0x00, 0x12, 0x34, 0x56]);

        let mut offline = NetCapDevice::new(FakeNetDevice::<4>::new(mac), NetCap::offline());
        assert_eq!(
            offline.transmit(&lan_pkt),
            Err(NetFault::PolicyDenied(NetDenyReason::OfflineScope))
        );

        let mut lan = NetCapDevice::new(offline.into_inner(), NetCap::lan_only());
        lan.transmit(&lan_pkt).unwrap();
        assert_eq!(
            lan.transmit(&web_pkt),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::LanOnly,
                class: IpClass::PublicInternet,
            }))
        );

        let mut internet = NetCapDevice::new(lan.into_inner(), NetCap::internet_only());
        internet.transmit(&web_pkt).unwrap();
        assert_eq!(
            internet.transmit(&lan_pkt),
            Err(NetFault::PolicyDenied(NetDenyReason::ScopeViolation {
                scope: NetScope::InternetOnly,
                class: IpClass::PrivateLan,
            }))
        );
    }

    #[test]
    fn linux_sim_badger_store_crash_injection_merkle_gc_and_virtio_bridge() {
        use badger_store::{
            BlockDevice as StoreBlockDevice, BlockId, BootTarget, CountedDevice,
            CrashInjectedDevice, CrashPolicy, DeviceFault, LogStore, ObjectStore, RootId,
            StoreFault, BLOCK_SIZE,
        };
        use badger_virtio::{
            BlockDevice as VirtioBlockDevice, BlockFault, FakeBlockDevice, SectorId,
        };

        /// Thin adapter bridging `badger-virtio::BlockDevice` into `badger-store::BlockDevice`.
        struct VirtioStoreBridge<B>(B);

        fn snapshot_virtio(
            src: &mut VirtioStoreBridge<FakeBlockDevice<48>>,
        ) -> VirtioStoreBridge<FakeBlockDevice<48>> {
            let mut dst = VirtioStoreBridge(FakeBlockDevice::<48>::new());
            let mut buf = [0u8; BLOCK_SIZE];
            for idx in 0..src.block_count() {
                src.read_block(BlockId::new(idx), &mut buf).unwrap();
                dst.write_block(BlockId::new(idx), &buf).unwrap();
            }
            dst.flush().unwrap();
            dst
        }

        impl<B: VirtioBlockDevice> StoreBlockDevice for VirtioStoreBridge<B> {
            fn block_count(&self) -> u64 {
                self.0.sector_count()
            }

            fn read_block(
                &mut self,
                id: BlockId,
                buf: &mut [u8; BLOCK_SIZE],
            ) -> Result<(), DeviceFault> {
                self.0
                    .read_sector(SectorId::new(id.raw()), buf)
                    .map_err(|e| match e {
                        BlockFault::OutOfBounds { limit, .. } => {
                            DeviceFault::OutOfBounds { block: id, limit }
                        }
                        BlockFault::ReadOnly => DeviceFault::ReadOnly,
                        _ => DeviceFault::IoError,
                    })
            }

            fn write_block(
                &mut self,
                id: BlockId,
                buf: &[u8; BLOCK_SIZE],
            ) -> Result<(), DeviceFault> {
                self.0
                    .write_sector(SectorId::new(id.raw()), buf)
                    .map_err(|e| match e {
                        BlockFault::OutOfBounds { limit, .. } => {
                            DeviceFault::OutOfBounds { block: id, limit }
                        }
                        BlockFault::ReadOnly => DeviceFault::ReadOnly,
                        _ => DeviceFault::IoError,
                    })
            }

            fn flush(&mut self) -> Result<(), DeviceFault> {
                self.0.flush().map_err(|_| DeviceFault::IoError)
            }
        }

        // 1. Format on top of VirtIO block bridge + CountedDevice + CrashInjectedDevice
        let mut raw_virtio = VirtioStoreBridge(FakeBlockDevice::<48>::new());
        let mut crash_dev =
            CrashInjectedDevice::<_, 16>::new(&mut raw_virtio, CrashPolicy::Healthy);
        let mut counted = CountedDevice::new(&mut crash_dev);
        let (bundle_bytes, bundle_root, data_v1, sys_v1) = {
            let mut store = LogStore::<_, 46, 16>::format(&mut counted, 6).unwrap();
            store.device_mut().reset_counters();

            // 2. Batched group commit: multi-chunk Merkle bundle + app data + system root v1
            let mut bundle_bytes = [0u8; 2_400];
            for (i, b) in bundle_bytes.iter_mut().enumerate() {
                *b = ((i * 17) ^ 0x5a) as u8;
            }
            let bundle_root = store.put_object(&bundle_bytes).unwrap();
            let data_v1 = store.put_object(b"app-state-v1").unwrap();
            let sys_v1 = store.put_object(b"badger-system-v1").unwrap();
            store.set_root(RootId::new(10), bundle_root).unwrap();
            store.set_root(RootId::new(11), data_v1).unwrap();
            store.pin_root(data_v1).unwrap();
            store.stage_system_root(sys_v1).unwrap();

            // Zero writes until group commit!
            assert_eq!(store.device().writes(), 0);
            let receipt = store.commit().unwrap();
            assert!(receipt.superblock_flipped());
            assert_eq!(store.device().superblock_writes(), 1);

            // Confirm system root v1 on healthy boot
            assert_eq!(store.begin_boot().unwrap(), BootTarget::Pending(sys_v1));
            store.confirm_system_root().unwrap();
            store.commit().unwrap();
            assert_eq!(store.begin_boot().unwrap(), BootTarget::Confirmed(sys_v1));
            (bundle_bytes, bundle_root, data_v1, sys_v1)
        };

        // 3. Exhaustive crash-injection matrix across every write # during a commit (including torn superblock)
        for fail_write in 1..=4 {
            for torn_bytes in [0usize, 64, 256, 480] {
                let mut clone_disk = snapshot_virtio(&mut raw_virtio);
                let mut sim_dev =
                    CrashInjectedDevice::<_, 16>::new(&mut clone_disk, CrashPolicy::Healthy);
                let (data_v2, commit_res) = {
                    let mut s = LogStore::<_, 46, 16>::mount(&mut sim_dev).unwrap();
                    let data_v2 = s.put_object(b"app-state-v2-crashed").unwrap();
                    s.set_root(RootId::new(11), data_v2).unwrap();
                    s.device_mut().arm(CrashPolicy::FailOnWrite {
                        write_number: fail_write,
                        torn_bytes,
                    });
                    (data_v2, s.commit())
                };
                sim_dev.power_cycle();

                let mut recovered = LogStore::<_, 46, 16>::mount(&mut sim_dev).unwrap();
                let mut check_bundle = [0u8; 2_400];
                let n = recovered
                    .read_object(bundle_root, &mut check_bundle)
                    .unwrap();
                assert_eq!(n, 2_400);
                assert_eq!(check_bundle, bundle_bytes);

                let resolved = recovered.resolve_root(RootId::new(11)).unwrap();
                if commit_res.is_ok() {
                    assert_eq!(resolved, data_v2);
                } else {
                    assert_eq!(resolved, data_v1);
                }
            }
        }

        // 4. Pending system update crash -> automatic fallback to confirmed v1
        let mut crash_dev =
            CrashInjectedDevice::<_, 16>::new(&mut raw_virtio, CrashPolicy::Healthy);
        {
            let mut s = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
            let sys_v2 = s.put_object(b"badger-system-v2-panic").unwrap();
            s.stage_system_root(sys_v2).unwrap();
            s.commit().unwrap();
            assert_eq!(s.begin_boot().unwrap(), BootTarget::Pending(sys_v2));
        }

        // Simulate abrupt reboot before confirm_system_root()
        crash_dev.power_cycle();
        let before_gc_used = {
            let mut fallback = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
            assert_eq!(
                fallback.begin_boot().unwrap(),
                BootTarget::Confirmed(sys_v1)
            );

            // 5. Drop container + unpin + GC with crash injection mid-GC, then recover & complete GC
            let before_gc_used = fallback.stats().log_used();
            fallback.remove_root(RootId::new(10)).unwrap();
            fallback.remove_root(RootId::new(11)).unwrap();
            fallback.unpin_root(data_v1).unwrap();
            fallback.commit().unwrap();

            fallback
                .device_mut()
                .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
            assert!(fallback.collect_garbage().is_err());
            before_gc_used
        };

        crash_dev.power_cycle();
        let mut clean = LogStore::<_, 46, 16>::mount(&mut crash_dev).unwrap();
        let report = clean.collect_garbage().unwrap();
        assert!(report.reclaimed_blocks() > 0);
        assert!(clean.stats().log_used() < before_gc_used);

        // Confirmed system root v1 is still intact and readable after GC!
        let mut sys_buf = [0u8; 32];
        let sys_len = clean.read_object(sys_v1, &mut sys_buf).unwrap();
        assert_eq!(&sys_buf[..sys_len], b"badger-system-v1");

        // Verify reserve exhaustion rejects over-allocation cleanly
        let mut filled = false;
        for i in 0u8..48 {
            let blob = [i; 128];
            let _ = clean.put_object(&blob);
            if clean.commit() == Err(StoreFault::ReserveExhausted) {
                clean.discard_batch();
                filled = true;
                break;
            }
        }
        assert!(
            filled,
            "store must enforce free-space reserve on full medium"
        );
    }

    #[test]
    fn linux_sim_capability_storage_service_realms_portals_quotas_and_crash_safety() {
        use badger_storage::{
            AccessMode, AppId, ChaCha20Poly1305, ContainerArchive, CountedStorage, PathFault,
            PortalFault, PortalRights, QuotaFault, QuotaLimit, RealmId, RealmKey, RealmStorage,
            ScopedPath, Storage, StorageFault,
        };
        use badger_store::{CrashInjectedDevice, CrashPolicy, FakeRamDisk, LogStore};

        // 1. Mount CrashInjectedDevice -> LogStore -> RealmStorage -> CountedStorage
        let disk = FakeRamDisk::<128>::new();
        let crash_dev = CrashInjectedDevice::<_, 32>::new(disk, CrashPolicy::Healthy);
        let store = LogStore::<_, 128, 32, 16, 4>::format(crash_dev, 8).unwrap();
        let (svc, owner) = RealmStorage::<_, _, 4, 8, 8, 8, 1024, 1600>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            0x5402_A6E0_0000_0001,
        );
        let mut storage = CountedStorage::new(svc);

        let alice = RealmId::new(1).unwrap();
        let bob = RealmId::new(2).unwrap();
        let notes = AppId::new(10).unwrap();
        let viewer = AppId::new(20).unwrap();

        let alice_key =
            RealmKey::derive_from_passphrase(b"alice-passphrase", b"alice-salt", 8).unwrap();
        let bob_key = RealmKey::derive_from_passphrase(b"bob-passphrase", b"bob-salt", 8).unwrap();

        storage
            .inner_mut()
            .create_realm(&owner, alice, QuotaLimit::new(512, 10))
            .unwrap();
        storage
            .inner_mut()
            .create_realm(&owner, bob, QuotaLimit::new(512, 10))
            .unwrap();

        let alice_cap = storage.inner_mut().unlock_realm(alice, alice_key).unwrap();
        let bob_cap = storage.inner_mut().unlock_realm(bob, bob_key).unwrap();

        // 2. Confined path traversal is impossible by construction
        assert_eq!(ScopedPath::parse("../escape"), Err(PathFault::DotSegment));
        assert_eq!(
            ScopedPath::parse("/etc/shadow"),
            Err(PathFault::AbsolutePath)
        );

        // 3. Install confined notes app (bundle/ + data/) in Alice's encrypted realm
        let mut bundle = ContainerArchive::<8, 1024>::new();
        let elf_path = ScopedPath::parse("bin/notes.elf").unwrap();
        bundle.put(elf_path, b"ELF-NOTES-V1").unwrap();
        bundle
            .put(ScopedPath::parse("manifest.toml").unwrap(), b"net=offline")
            .unwrap();

        let rec = storage
            .inner_mut()
            .install_package(&alice_cap, notes, 1, &bundle, QuotaLimit::new(128, 6))
            .unwrap();

        let doc_path = ScopedPath::parse("docs/plan.md").unwrap();
        storage
            .write_data_entry(&rec.data_cap(), &doc_path, b"v1-committed-secret")
            .unwrap();

        // 4. Crash injection during write_data_entry rolls back cleanly without corrupting v1
        storage
            .inner_mut()
            .store_mut()
            .device_mut()
            .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
        assert!(storage
            .write_data_entry(&rec.data_cap(), &doc_path, b"v2-crashed-mid-flush")
            .is_err());
        storage
            .inner_mut()
            .store_mut()
            .device_mut()
            .arm(CrashPolicy::Healthy);

        let mut buf = [0u8; 64];
        let n = storage
            .read_data_entry(&rec.data_cap(), &doc_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..n], b"v1-committed-secret");

        // 5. Quota enforcement rejects oversized write without altering state
        assert!(matches!(
            storage.write_data_entry(&rec.data_cap(), &doc_path, &[0x55; 120]),
            Err(StorageFault::Quota(
                QuotaFault::ContainerBytesExceeded { .. }
            ))
        ));

        // 6. Single-file File Picker Portal grant with monotonic attenuation + revocation
        let portal_rw = storage
            .inner_mut()
            .issue_portal(&alice_cap, notes, doc_path, viewer, PortalRights::ReadWrite)
            .unwrap();
        let portal_ro = portal_rw.attenuate(PortalRights::ReadOnly).unwrap();
        assert_eq!(
            storage.write_portal(&portal_ro, b"denied"),
            Err(StorageFault::Portal(PortalFault::ReadOnlyPortal))
        );
        storage.write_portal(&portal_rw, b"v2-portal-edit").unwrap();
        let m = storage.read_portal(&portal_ro, &mut buf).unwrap();
        assert_eq!(&buf[..m], b"v2-portal-edit");

        // 7. Local ReadOnly container sharing via attenuated DataCap
        let shared_ro = rec.data_cap().attenuate(AccessMode::ReadOnly).unwrap();
        assert_eq!(
            storage.write_data_entry(&shared_ro, &doc_path, b"nope"),
            Err(StorageFault::DataReadOnly)
        );

        // 8. Crypto-shred Alice's realm -> irreversible erasure; Bob's realm remains intact
        storage.inner_mut().crypto_shred_realm(alice_cap).unwrap();
        assert_eq!(
            storage.read_data_entry(&rec.data_cap(), &doc_path, &mut buf),
            Err(StorageFault::RealmShredded(alice))
        );
        assert_eq!(
            storage.read_portal(&portal_ro, &mut buf),
            Err(StorageFault::Portal(PortalFault::RevokedOrNotFound(
                portal_ro.id()
            )))
        );
        assert!(
            storage
                .inner_mut()
                .collect_garbage()
                .unwrap()
                .reclaimed_blocks()
                > 0
        );

        let bob_rec = storage
            .inner_mut()
            .install_package(&bob_cap, notes, 1, &bundle, QuotaLimit::new(128, 6))
            .unwrap();
        storage
            .write_data_entry(&bob_rec.data_cap(), &doc_path, b"bob-isolated-ok")
            .unwrap();
        let b_len = storage
            .read_data_entry(&bob_rec.data_cap(), &doc_path, &mut buf)
            .unwrap();
        assert_eq!(&buf[..b_len], b"bob-isolated-ok");
    }

    #[test]
    fn privacy_services_end_to_end_trusted_path_settings_clipboard_and_media() {
        use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
        use badger_privacy::{
            AuditedClipboard, AuditedConsole, AuditedMediaGate, AuditedSettings, ClipboardChannel,
            ClipboardFault, CompositorInput, DriverCapProfile, FakeSensor, GestureClipboard,
            GestureKind, HardwareMuteSwitch, LockoutConsole, MediaFault, MediaGate,
            NetworkBlindSensor, OperatorConsole, RingAuditLog, SameRealmClipboard,
            SecureAttentionKey, Sensor, SensorKind, SessionAuthority, SessionMediaGate, SettingKey,
            SettingValue, SettingsCatalog, SettingsVault, SingleConsumeClipboard, Theme, UserId,
            WindowId,
        };
        use badger_storage::{
            AccessMode, AppId, ChaCha20Poly1305, QuotaLimit, RealmId, RealmStorage,
        };
        use badger_store::{ContentHash, FakeRamDisk, LogStore};

        // 1. Sudo-free Multi-User Login & Trusted Path Operator Console
        let owner = UserId::new(1).unwrap();
        let owner_realm = RealmId::new(1).unwrap();
        let alice = UserId::new(2).unwrap();
        let alice_realm = RealmId::new(2).unwrap();
        let bob = UserId::new(3).unwrap();
        let bob_realm = RealmId::new(3).unwrap();

        let mut sak = SecureAttentionKey::new(0x7001);
        let base_console: OperatorConsole = OperatorConsole::bootstrap(
            0x7001,
            owner,
            owner_realm,
            b"owner-trusted-pass",
            QuotaLimit::new(4096, 32),
        )
        .unwrap();
        let mut console = AuditedConsole::new(
            LockoutConsole::new(base_console, 3),
            RingAuditLog::<32>::new(),
        );

        let admin = console
            .enter_operator_console(sak.press(), b"owner-trusted-pass")
            .unwrap();
        console
            .create_user(
                &admin,
                alice,
                alice_realm,
                b"alice-pass",
                QuotaLimit::new(2048, 16),
            )
            .unwrap();
        console
            .create_user(
                &admin,
                bob,
                bob_realm,
                b"bob-pass",
                QuotaLimit::new(2048, 16),
            )
            .unwrap();
        console
            .stage_os_update(&admin, 1, ContentHash::from_bytes([0x42; 32]))
            .unwrap();
        assert_eq!(console.confirm_os_update(&admin), Ok(1));
        console.exit_operator_console(admin).unwrap();

        let alice_session = console
            .login_user(alice, b"alice-pass", ChannelHandle::new(CapSlot::new(10)))
            .unwrap();
        let call_app = AppId::new(50).unwrap();
        let share = console
            .share_container(
                &alice_session,
                bob_realm,
                call_app,
                AccessMode::ReadOnly,
                ChannelHandle::new(CapSlot::new(11)),
            )
            .unwrap();
        assert_eq!(share.mode(), AccessMode::ReadOnly);

        // 2. Protected System Settings Service: app proposal requires Trusted Path confirmation
        let settings_page = FrozenPage::new(CapSlot::new(20));
        let mut settings = AuditedSettings::new(
            SettingsVault::<8>::new(0x7001, settings_page),
            RingAuditLog::<16>::new(),
        );
        let pid = settings
            .propose(
                call_app,
                SettingKey::Theme,
                SettingValue::Theme(Theme::Dark),
            )
            .unwrap();
        assert_eq!(settings.snapshot().theme(), Theme::Light);
        let snap = settings.confirm(sak.press(), pid).unwrap();
        assert_eq!(snap.theme(), Theme::Dark);
        assert_eq!(snap.revision(), 2);

        // 3. Gesture-Only Compositor Clipboard with same-realm & single-consume decorators
        let mut input = CompositorInput::new(0x9001);
        let mut gesture_clip = GestureClipboard::new(0x9001);
        let mut same_realm =
            SameRealmClipboard::new(&mut gesture_clip as &mut dyn ClipboardChannel);
        let mut single = SingleConsumeClipboard::new(&mut same_realm as &mut dyn ClipboardChannel);
        let mut clipboard = AuditedClipboard::new(
            &mut single as &mut dyn ClipboardChannel,
            RingAuditLog::<16>::new(),
        );
        let win_a1 = WindowId::new(1).unwrap();
        let win_a2 = WindowId::new(2).unwrap();
        let win_b1 = WindowId::new(3).unwrap();
        let clip_page = FrozenPage::new(CapSlot::new(30));

        clipboard
            .stage(
                input.emit(GestureKind::Copy, win_a1, alice_realm),
                clip_page,
                256,
            )
            .unwrap();
        assert_eq!(
            clipboard.transfer(input.emit(GestureKind::Paste, win_b1, bob_realm)),
            Err(ClipboardFault::CrossRealmDenied {
                source: alice_realm,
                target: bob_realm
            })
        );
        let delivery = clipboard
            .transfer(input.emit(GestureKind::Paste, win_a2, alice_realm))
            .unwrap();
        assert_eq!(delivery.page(), clip_page);
        assert!(!clipboard.has_staged());

        // 4. Media/Sensor Broker: network-blind drivers, consent, indicator & DMA cut-off
        let mic = NetworkBlindSensor::new(FakeSensor::new(
            SensorKind::Microphone,
            DriverCapProfile::isolated_hardware(1, 1, 1),
            100,
        ));
        let cam = NetworkBlindSensor::new(FakeSensor::new(
            SensorKind::Camera,
            DriverCapProfile::isolated_hardware(1, 1, 1),
            200,
        ));
        let mut media = AuditedMediaGate::new(
            HardwareMuteSwitch::new(SessionMediaGate::<_, _, 4>::new(0x7001, mic, cam).unwrap()),
            RingAuditLog::<16>::new(),
        );
        let mic_cap = media
            .open_session(
                sak.press(),
                SensorKind::Microphone,
                call_app,
                win_a1,
                ChannelHandle::new(CapSlot::new(40)),
            )
            .unwrap();
        assert!(media.indicator().mic_active());
        assert_eq!(media.deliver_frame(&mic_cap).unwrap().slot().index(), 100);
        assert_eq!(media.inner_mut().mute(SensorKind::Microphone), 1);
        assert!(!media.indicator().mic_active());
        assert!(!media.inner().inner().mic_driver().inner().is_dma_active());
        assert_eq!(
            media.deliver_frame(&mic_cap),
            Err(MediaFault::HardwareMuted(SensorKind::Microphone))
        );

        // 5. Owner deletes Alice from Operator Console and purges her encrypted realm without decrypting
        console.logout_user(alice_session).unwrap();
        let disk = FakeRamDisk::<64>::new();
        let store = LogStore::<_, 64, 16, 8, 4>::format(disk, 4).unwrap();
        let (mut storage, owner_storage_cap) =
            RealmStorage::<_, _, 4, 4, 8, 8, 512, 1024>::bootstrap(
                store,
                ChaCha20Poly1305::new(),
                0x7001,
            );
        storage
            .create_realm(&owner_storage_cap, alice_realm, QuotaLimit::new(2048, 16))
            .unwrap();

        let admin2 = console
            .enter_operator_console(sak.press(), b"owner-trusted-pass")
            .unwrap();
        let purged_realm = console.delete_user(&admin2, alice).unwrap();
        assert_eq!(purged_realm, alice_realm);
        storage
            .purge_realm(&owner_storage_cap, purged_realm)
            .unwrap();
        console.exit_operator_console(admin2).unwrap();
    }

    #[test]
    fn dynamic_elf_loader_and_interactive_shell_end_to_end_from_storage_bundles() {
        use badger_abi::{CapSlot, ChannelHandle, FrozenPage};
        use badger_loader::{
            AppLaunch, AuditedLaunch, BundleElfSource, DynamicAppLaunch, ElfArch, FakePageCanvas,
            LoaderAuditEvent, PagePerm, RingLoaderLog, SlidingAslrBias, SyntheticElf,
            DEFAULT_BUNDLE_ELF_PATH,
        };
        use badger_privacy::{
            OperatorConsole, SecureAttentionKey, SessionAuthority, SettingsCatalog, SettingsVault,
            UserId,
        };
        use badger_shell::{
            BufferedTerminal, InteractiveShell, PromptedTerminal, RealmShellEnv, ShellEnv,
            TranscriptTerminal,
        };
        use badger_storage::{
            AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
            ScopedPath,
        };
        use badger_store::{FakeRamDisk, LogStore, Sha256};

        // 1. Provision encrypted user realm in badger-storage and install two PIE demo app bundles
        let disk = FakeRamDisk::<32>::new();
        let store = LogStore::<_, 32, 16, 8, 4>::format(disk, 4).unwrap();
        let (mut storage, owner_cap) = RealmStorage::<_, _, 2, 4, 4, 4, 1536, 2048>::bootstrap(
            store,
            ChaCha20Poly1305::new(),
            0x8001,
        );

        let alice_realm = RealmId::new(2).unwrap();
        let demo_calc = AppId::new(100).unwrap();
        let demo_echo = AppId::new(101).unwrap();
        storage
            .create_realm(&owner_cap, alice_realm, QuotaLimit::new(8192, 32))
            .unwrap();
        let alice_key = RealmKey::derive_from_passphrase(b"alice-realm-key", b"salt-2", 8).unwrap();
        let alice_realm_cap = storage.unlock_realm(alice_realm, alice_key).unwrap();

        let elf_path = ScopedPath::parse(DEFAULT_BUNDLE_ELF_PATH).unwrap();

        let mut calc_elf = [0u8; 0x600];
        let calc_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut calc_elf)
            .unwrap();
        let mut calc_hasher = Sha256::new();
        calc_hasher.update(&calc_elf[..calc_len]);
        let calc_digest = calc_hasher.finalize();
        let mut calc_bundle = ContainerArchive::<4, 1536>::new();
        calc_bundle.put(elf_path, &calc_elf[..calc_len]).unwrap();
        let calc_rec = storage
            .install_package(
                &alice_realm_cap,
                demo_calc,
                1,
                &calc_bundle,
                QuotaLimit::new(2048, 8),
            )
            .unwrap();

        let mut echo_elf = [0u8; 0x600];
        let echo_len = SyntheticElf::aarch64_pie(0x1200)
            .write_into(&mut echo_elf)
            .unwrap();
        let mut echo_hasher = Sha256::new();
        echo_hasher.update(&echo_elf[..echo_len]);
        let echo_digest = echo_hasher.finalize();
        let mut echo_bundle = ContainerArchive::<4, 1536>::new();
        echo_bundle.put(elf_path, &echo_elf[..echo_len]).unwrap();
        let echo_rec = storage
            .install_package(
                &alice_realm_cap,
                demo_echo,
                1,
                &echo_bundle,
                QuotaLimit::new(2048, 8),
            )
            .unwrap();

        // 2. Wire BundleElfSource -> SizeBoundedSource -> DigestVerifiedSource
        let mut bundle_source = BundleElfSource::<_, 4>::new(storage).unwrap();
        bundle_source
            .register_bundle(calc_rec.bundle_cap())
            .unwrap();
        bundle_source
            .register_bundle(echo_rec.bundle_cap())
            .unwrap();
        let mut verified_source =
            badger_loader::VerifiedElfSource::<_, 4>::new(bundle_source, 2048);
        verified_source.pin(demo_calc, calc_digest).unwrap();
        verified_source.pin(demo_echo, echo_digest).unwrap();

        // 3. Compose DynamicAppLaunch -> HardenedAppLaunch -> AuditedLaunch via &mut dyn AppLaunch
        let mut core_loader = DynamicAppLaunch::<_, _, 4>::new(
            SlidingAslrBias::default_user_window(0xbad6_e205),
            FakePageCanvas::<8>::new(),
        );
        let bias2 = {
            let mut hardened = badger_loader::HardenedAppLaunch::new(
                &mut core_loader as &mut dyn badger_loader::AppLaunch,
                ElfArch::Aarch64,
                4,
                8,
            );
            let loader = AuditedLaunch::new(
                &mut hardened as &mut dyn badger_loader::AppLaunch,
                RingLoaderLog::<16>::new(),
            );

            // 4. Authenticate unprivileged Alice session via Trusted Path OperatorConsole
            let owner_user = UserId::new(1).unwrap();
            let owner_realm = RealmId::new(1).unwrap();
            let alice_user = UserId::new(2).unwrap();
            let mut op = OperatorConsole::<4, 4>::bootstrap(
                0x8002,
                owner_user,
                owner_realm,
                b"owner-pass",
                QuotaLimit::new(16384, 32),
            )
            .unwrap();
            let mut sak = SecureAttentionKey::new(0x8002);
            let admin = op
                .enter_operator_console(sak.press(), b"owner-pass")
                .unwrap();
            op.create_user(
                &admin,
                alice_user,
                alice_realm,
                b"alice-pass",
                QuotaLimit::new(16384, 32),
            )
            .unwrap();
            op.exit_operator_console(admin).unwrap();
            let alice_session = op
                .login_user(
                    alice_user,
                    b"alice-pass",
                    ChannelHandle::new(CapSlot::new(1)),
                )
                .unwrap();

            let settings =
                SettingsVault::<4>::new(0x8002, FrozenPage::new(CapSlot::new(2))).snapshot();
            let mut env = RealmShellEnv::<_, _, 2048>::new(
                Some(alice_session),
                &mut verified_source as &mut dyn badger_loader::ElfSource,
                loader,
                settings,
            );
            assert!(env.register_alias("demo-calc", demo_calc));
            assert!(env.register_alias("demo-echo", demo_echo));

            // 5. Run InteractiveShell through PromptedTerminal + TranscriptTerminal
            let mut mem_term = BufferedTerminal::<32, 128>::new();
            for line in [
                "whoami",
                "apps",
                "run demo-calc",
                "run demo-echo",
                "ps",
                "sudo kill 1",
                "kill 1",
                "ps",
                "exit",
            ] {
                mem_term.push_input(line).unwrap();
            }
            let mut term = TranscriptTerminal::<_, 32, 128>::new(PromptedTerminal::new(
                mem_term,
                "badger[alice]> ",
            ));

            let mut shell =
                InteractiveShell::new(env, &mut term as &mut dyn badger_shell::Terminal);
            let steps = shell.run_until_exit().unwrap();
            assert_eq!(steps, 9);
            assert!(shell.env().is_exiting());

            // Verify loader audit trail recorded 2 loads + 1 unload
            let loader_log = shell.env().loader().sink();
            assert_eq!(loader_log.len(), 3);
            assert!(matches!(
                loader_log.get(0),
                Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == demo_calc
            ));
            assert!(matches!(
                loader_log.get(1),
                Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == demo_echo
            ));
            assert!(matches!(
                loader_log.get(2),
                Some(LoaderAuditEvent::AppUnloaded { .. })
            ));

            // Verify demo-echo (inst#2) remains mapped with W^X + RELRO frozen and relocated pointer
            let inst2 = shell
                .env()
                .loader()
                .instance(badger_loader::InstanceId::new(2))
                .expect("inst#2 active");
            inst2.image().bias().raw()
        };
        let canvas = core_loader.canvas();
        assert_eq!(
            canvas.page_perm(2, bias2 + 0x1000),
            Some(PagePerm::ReadExecute)
        );
        assert_eq!(
            canvas.page_perm(2, bias2 + 0x2000),
            Some(PagePerm::ReadOnly)
        );
        assert_eq!(canvas.read_u64(2, bias2 + 0x2000), Some(bias2 + 0x1200));
    }

    #[test]
    fn raspberry_pi_gpio_mailbox_dma_and_sd_emmc_store_end_to_end() {
        use badger_rpi::{
            BcmEmmc, BcmGpio, BoardProfile, BoundedBusMap, BusAddressMap, ClockId, CountedMailbox,
            DirectBusMap, DmaChannelId, DmaTransferRequest, Dreq, FakeEmmcBus, FakeMailbox,
            FakeMmioBus, FakeSocDma, FirmwareQueries, GpioBank, GpioFault, GpioPin, IommuSupport,
            MailboxFault, PinFunction, PinLevel, PinMask, PinPull, PowerDeviceId, PowerState,
            PropertyMailbox, PropertyTag, ReadOnlySd, RetriedMailbox, Rp1Gpio, RpiDmaFault,
            RpiModel, SafeGpio, SafeSd, SafeSocDma, SdBlockDevice, SdFault, SocDma,
            TagFilteredMailbox, TransferMode, SD_SECTOR_BYTES,
        };
        use badger_store::{
            BlockDevice as StoreBlockDevice, BlockId, DeviceFault, BLOCK_SIZE as STORE_BLOCK_BYTES,
        };

        /// Adapter bridging `badger-rpi::SdBlockDevice` (512B sectors) to `badger-store::BlockDevice` (4 KiB blocks).
        struct RpiSdStoreBridge<S> {
            sd: S,
        }

        impl<S> RpiSdStoreBridge<S> {
            const fn new(sd: S) -> Self {
                Self { sd }
            }
        }

        impl<S: SdBlockDevice> StoreBlockDevice for RpiSdStoreBridge<S> {
            fn block_count(&self) -> u64 {
                self.sd.sector_count()
            }

            fn read_block(
                &mut self,
                id: BlockId,
                dst: &mut [u8; STORE_BLOCK_BYTES],
            ) -> Result<(), DeviceFault> {
                self.sd
                    .read_sector(id.raw(), dst)
                    .map_err(|_| DeviceFault::IoError)
            }

            fn write_block(
                &mut self,
                id: BlockId,
                src: &[u8; STORE_BLOCK_BYTES],
            ) -> Result<(), DeviceFault> {
                self.sd
                    .write_sector(id.raw(), src)
                    .map_err(|_| DeviceFault::IoError)
            }

            fn flush(&mut self) -> Result<(), DeviceFault> {
                self.sd.flush().map_err(|_| DeviceFault::IoError)
            }
        }

        // 1. Verify Pi 3 / Pi 4 / Pi 5 profiles & bus maps
        let pi3 = BoardProfile::for_model(RpiModel::Pi3B);
        let pi4 = BoardProfile::for_model(RpiModel::Pi4B);
        let pi5 = BoardProfile::for_model(RpiModel::Pi5);
        assert_eq!(pi3.iommu(), IommuSupport::Absent);
        assert_eq!(pi4.iommu(), IommuSupport::Absent);
        assert_eq!(pi5.iommu(), IommuSupport::Present);
        assert_eq!(
            BoundedBusMap::new(DirectBusMap::new(), 0x0, 0x2_0000_0000)
                .to_bus_addr(0x1_0000_0000, 32)
                .unwrap()
                .raw(),
            0x1_0000_0000
        );

        // 2. Confined Pi 4 GPIO (UART0 pins 14/15 + LED pin 42) & Pi 5 RP1 GPIO
        let p14 = GpioPin::new(14).unwrap();
        let p15 = GpioPin::new(15).unwrap();
        let p42 = GpioPin::new(42).unwrap();
        let p18 = GpioPin::new(18).unwrap();
        let allowed = PinMask::single(p14)
            .union(PinMask::single(p15))
            .union(PinMask::single(p42));
        let mut gpio = SafeGpio::new(BcmGpio::pi4(FakeMmioBus::<64>::new()), allowed);
        gpio.set_function(p14, PinFunction::Alt0).unwrap();
        gpio.set_pull(p15, PinPull::PullUp).unwrap();
        gpio.set_function(p42, PinFunction::Output).unwrap();
        gpio.write_level(p42, PinLevel::High).unwrap();
        assert_eq!(
            gpio.write_level(p18, PinLevel::High),
            Err(GpioFault::PinNotAllowed(18))
        );
        assert_eq!(gpio.metrics().denied_ops(), 1);

        let mut rp1 = Rp1Gpio::pi5_bank0(FakeMmioBus::<256>::new());
        let p4 = GpioPin::new(4).unwrap();
        rp1.set_function(p4, PinFunction::Output).unwrap();
        rp1.write_level(p4, PinLevel::High).unwrap();

        // 3. VideoCore Property Mailbox with tag allowlist + retry + telemetry
        let mut filtered_mbox = TagFilteredMailbox::new(
            FakeMailbox::new(0x00c0_3114, 0x3b40_0000, 200_000_000, 47_500, 1),
            [
                PropertyTag::GetBoardRevision,
                PropertyTag::SetPowerState,
                PropertyTag::GetClockRate,
            ],
        );
        let mut retried_mbox =
            RetriedMailbox::new(&mut filtered_mbox as &mut dyn PropertyMailbox, 2);
        let mbox = CountedMailbox::new(&mut retried_mbox as &mut dyn PropertyMailbox);
        let mut fw = FirmwareQueries::new(mbox, 0x0010_0000);
        assert_eq!(fw.board_revision().unwrap(), 0x00c0_3114);
        assert_eq!(
            fw.set_power_state(PowerDeviceId::SdCard, PowerState::On)
                .unwrap(),
            1
        );
        assert_eq!(fw.clock_rate_hz(ClockId::Emmc2).unwrap(), 200_000_000);
        assert_eq!(
            fw.temperature_millic(),
            Err(MailboxFault::TagNotAllowed(
                PropertyTag::GetTemperature.id()
            ))
        );

        // 4. Central SoC DMA with channel confinement, byte quota & DMA Quarantine quiesce()
        let ch4 = DmaChannelId::new(4).unwrap();
        let ch6 = DmaChannelId::new(6).unwrap();
        let mut dma = SafeSocDma::new(FakeSocDma::new(), ch4, 4096);
        let receipt = dma
            .submit(DmaTransferRequest::new(
                ch4,
                0x0010_0000,
                0x0020_0000,
                0x0030_0000,
                512,
                TransferMode::PeripheralToMemory(Dreq::Emmc),
            ))
            .unwrap();
        assert_eq!(receipt.bytes_transferred(), 512);
        assert_eq!(
            dma.submit(DmaTransferRequest::new(
                ch6,
                0x0010_0000,
                0x0020_0000,
                0x0030_0000,
                512,
                TransferMode::MemoryToMemory,
            )),
            Err(RpiDmaFault::ChannelNotAllowed {
                expected: 4,
                actual: 6
            })
        );
        dma.quiesce(ch4).unwrap();
        assert_eq!(dma.metrics().quiesces(), 1);

        // 5. SD/EMMC2 controller init + partition confinement + ReadOnlySd + badger-store bridge
        let emmc = BcmEmmc::init(FakeEmmcBus::<64>::new(), 64, 32).unwrap();
        let mut part = SafeSd::new(emmc, 8, 32);
        let mut sec = [0_u8; SD_SECTOR_BYTES];
        sec[0..11].copy_from_slice(b"RPI-BADGER!");
        part.write_sector(0, &sec).unwrap();
        let mut readback = [0_u8; SD_SECTOR_BYTES];
        part.read_sector(0, &mut readback).unwrap();
        assert_eq!(readback, sec);

        // Verify ReadOnlySd decorator blocks writes
        let mut ro = ReadOnlySd::new(part);
        assert_eq!(ro.write_sector(0, &sec), Err(SdFault::ReadOnly));

        // Verify RpiSdStoreBridge reads/writes 512B badger-store blocks cleanly over EMMC2
        let emmc_store = BcmEmmc::init(FakeEmmcBus::<64>::new(), 64, 32).unwrap();
        let mut bridge = RpiSdStoreBridge::new(SafeSd::new(emmc_store, 0, 64));
        assert_eq!(bridge.block_count(), 64);
        let block = [0xa5_u8; STORE_BLOCK_BYTES];
        bridge.write_block(BlockId::new(1), &block).unwrap();
        bridge.flush().unwrap();
        let mut got_block = [0_u8; STORE_BLOCK_BYTES];
        bridge.read_block(BlockId::new(1), &mut got_block).unwrap();
        assert_eq!(got_block, block);
    }

    #[test]
    fn riscv64_adapter_runs_unmodified_badger_core_microkernel_and_matches_badger_abi() {
        use badger_abi::WireFrame;
        use badger_core::{
            BannerKernel, CapSlot, CapTransfer, Console, DriverAdmissionPolicy, FakeConsole,
            FakeIrqChip, HardwareSubstrate, IpcVerb, Kernel, KernelEvent, KernelIntent, LiveKernel,
            Microkernel, SyscallPayload,
        };
        use badger_riscv64::{
            AuditedPlatform, CanonicalContextBank, CountedConsole, CountedContextBank, CountedMmu,
            CrlfConsole, FakeCpuControl, FakeTimebase, FakeTlbFence, MonotonicTimebase,
            PrefixedConsole, RingTrapQueue, Riscv64Cpu, Riscv64Platform, RiscvContextBank,
            RiscvSyscallAbi, RiscvTimer, SafeSv39Mmu, Sv39Mmu, TrapFrame,
        };

        // 1. Verify badger-abi WireFrame matches RiscvSyscallAbi (a0..a7) bit-for-bit
        let wire = WireFrame::request(
            badger_abi::IpcVerb::Call,
            badger_abi::CapSlot::new(3),
            [10, 20, 30, 40, 50, 60],
            badger_abi::CapTransfer::Freeze(badger_abi::CapSlot::new(7)),
        );
        let mut frame = TrapFrame::for_user(0x0040_0000, 0x0080_0000, 0);
        frame.regs_mut()[10..16].copy_from_slice(wire.words());
        frame.regs_mut()[16] = wire.control_reg();
        frame.regs_mut()[17] = wire.slots_reg();
        frame.record_cause(8, 0); // U-mode ecall
        let expected = SyscallPayload::ipc_request(
            IpcVerb::Call,
            CapSlot::new(3),
            [10, 20, 30, 40, 50, 60],
            CapTransfer::Freeze(CapSlot::new(7)),
        );
        assert_eq!(
            frame.to_kernel_event(),
            Some(KernelEvent::Syscall(expected))
        );
        assert_eq!(
            RiscvSyscallAbi::from_regs(frame.regs()).to_payload(),
            expected
        );

        // 2. Compose full RISC-V 64 platform with Yegor decorators and boot unmodified Microkernel
        let mmu = CountedMmu::new(SafeSv39Mmu::new(
            Sv39Mmu::<FakeTlbFence, 8, 16>::new(FakeTlbFence::new(), 0x8040_0000),
            7,
        ));
        let irq = FakeIrqChip::<16, 8>::new();
        let timer = RiscvTimer::virt(MonotonicTimebase::new(FakeTimebase::new(0)));
        let ctx = CountedContextBank::new(CanonicalContextBank::new(RiscvContextBank::<4>::new()));
        let substrate = HardwareSubstrate::with_contexts(mmu, irq, timer, ctx);

        let mut traps = RingTrapQueue::<4>::new();
        assert!(traps.push(KernelEvent::Syscall(expected)));
        let mut platform = AuditedPlatform::new(Riscv64Platform::new(
            Riscv64Cpu::qemu_virt(FakeCpuControl::new()),
            traps,
            substrate,
        ));
        assert_eq!(
            platform.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );
        platform
            .apply(KernelIntent::MapPage {
                domain: DomainId::new(1),
                page: VirtualPage::from_aligned(0x0040_0000).unwrap(),
                frame: FrameAddress::from_aligned(0x8050_0000).unwrap(),
                access: PageAccess::ReadExecute,
            })
            .unwrap();

        let mut raw_console = FakeConsole::<512>::new();
        let (bytes, lines) = {
            let mut crlf = CrlfConsole::new(&mut raw_console as &mut dyn Console);
            let mut prefixed = PrefixedConsole::new("[rv64] ", &mut crlf as &mut dyn Console);
            let mut console = CountedConsole::new(&mut prefixed as &mut dyn Console);
            let mut live =
                BannerKernel::new("Badger OS - RISC-V 64 Test", Microkernel::new(platform))
                    .boot(&mut console);
            live.step();
            live.step();
            (console.bytes(), console.lines())
        };

        assert!(bytes > 0);
        assert!(lines >= 2);
        let log = raw_console.text().unwrap();
        assert!(log.contains("Badger OS - RISC-V 64 Test"));
        assert!(log.contains("RV64GC"));
    }

    #[test]
    fn build_and_loader_verification_policies_follow_negotiated_hardware_capabilities() {
        use badger_core::{AsidSupport, HardwareCapabilities, IommuSupport, PacSupport};
        use badger_loader::{
            AppLaunch, AuditedLaunch, BoardSecurityPolicy, BoardSecurityProfile, BuildAttestation,
            DmaCrateGuarantee, DriverClass, DynamicAppLaunch, ElfArch, ElfKind, FakePageCanvas,
            FakeProvenanceSource, HardenedAppLaunch, IommuPresence, LaunchRequest,
            LoaderAuditEvent, LoaderFault, PacHardening, PacPresence, PolicyGatedLaunch,
            PolicyViolation, RingLoaderLog, SlidingAslrBias, SyntheticElf, UnsafeCodeGuarantee,
        };
        use badger_storage::{AppId, RealmId};
        use badger_store::Sha256;

        let map_profile = |caps: HardwareCapabilities| {
            let iommu = match caps.bus_master_policy() {
                DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu => {
                    IommuPresence::HardwareIsolated
                }
                DriverAdmissionPolicy::RequireVerifiedSafeRust => IommuPresence::Absent,
            };
            let pac = match caps.bus_master_policy() {
                DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu => PacPresence::Hardware,
                DriverAdmissionPolicy::RequireVerifiedSafeRust => PacPresence::Absent,
            };
            BoardSecurityProfile::new(iommu, pac)
        };

        let realm = RealmId::new(1).expect("realm");
        let raw_nvme = AppId::new(300).expect("app");
        let unsafe_nvme = AppId::new(301).expect("app");
        let safe_nvme = AppId::new(302).expect("app");

        let mut elf_buf = [0u8; 0x600];
        let elf_len = SyntheticElf::new(ElfArch::Aarch64, ElfKind::Pie, true, 0x1200)
            .write_into(&mut elf_buf)
            .expect("pie elf");
        let elf = &elf_buf[..elf_len];

        let mut hasher = Sha256::new();
        hasher.update(elf);
        let digest = hasher.finalize();

        // 1. IOMMU-less board (Raspberry Pi 3/4 or QEMU virt without SMMU)
        let iommu_less_caps = HardwareCapabilities::new(
            AsidSupport::Absent,
            IommuSupport::Absent,
            PacSupport::Absent,
        );
        assert_eq!(
            iommu_less_caps.bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );

        let mut provenance = FakeProvenanceSource::<8>::new();
        provenance
            .register(
                LaunchRequest::new(realm, unsafe_nvme),
                BuildAttestation::new(
                    digest,
                    DriverClass::BusMasterDriver,
                    UnsafeCodeGuarantee::Unverified,
                    DmaCrateGuarantee::VerifiedBadgerDma,
                    PacHardening::SoftwareCfiHardened,
                ),
            )
            .expect("register unsafe nvme");
        provenance
            .register(
                LaunchRequest::new(realm, safe_nvme),
                BuildAttestation::verified_safe_bus_master(elf),
            )
            .expect("register safe nvme");

        let mut dynamic = DynamicAppLaunch::<_, _, 8>::new(
            SlidingAslrBias::default_user_window(19),
            FakePageCanvas::<16>::new(),
        );
        let mut hardened = HardenedAppLaunch::new(
            &mut dynamic as &mut dyn badger_loader::AppLaunch,
            ElfArch::Aarch64,
            4,
            16,
        );
        let mut gated = PolicyGatedLaunch::new(
            &mut hardened as &mut dyn badger_loader::AppLaunch,
            BoardSecurityPolicy::from_profile(map_profile(iommu_less_caps)),
            provenance,
        );
        let mut strict_loader = AuditedLaunch::new(
            &mut gated as &mut dyn badger_loader::AppLaunch,
            RingLoaderLog::<16>::new(),
        );

        // Unattested binary bus-master driver is rejected fail-closed.
        assert_eq!(
            strict_loader
                .load(LaunchRequest::new(realm, raw_nvme), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::UntrustedBusMasterRejected)
        );
        // Bus-master driver without #![forbid(unsafe_code)] is rejected.
        assert_eq!(
            strict_loader
                .load(LaunchRequest::new(realm, unsafe_nvme), elf)
                .unwrap_err(),
            LoaderFault::Policy(PolicyViolation::UnsafeCodeForbidden)
        );
        // Verified safe-Rust bus-master driver (#![forbid(unsafe_code)] + badger-dma + CFI + RELRO) loads cleanly.
        let admitted = strict_loader
            .load(LaunchRequest::new(realm, safe_nvme), elf)
            .expect("verified safe-Rust bus-master driver must load");
        assert_eq!(admitted.app(), safe_nvme);
        assert_eq!(strict_loader.sink().len(), 3);
        assert!(matches!(
            strict_loader.sink().get(2),
            Some(LoaderAuditEvent::AppLoaded { app, .. }) if app == safe_nvme
        ));

        // 2. IOMMU-isolated board admits untrusted RELRO binary bus-master drivers
        let iommu_caps = HardwareCapabilities::new(
            AsidSupport::Hardware { bits: 16 },
            IommuSupport::HardwareIsolated,
            PacSupport::Hardware,
        );
        assert_eq!(
            iommu_caps.bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );
        let mut iommu_loader = PolicyGatedLaunch::new(
            DynamicAppLaunch::<_, _, 4>::new(
                SlidingAslrBias::default_user_window(23),
                FakePageCanvas::<16>::new(),
            ),
            BoardSecurityPolicy::from_profile(map_profile(iommu_caps)),
            FakeProvenanceSource::<4>::new(),
        );
        let binary_drv = iommu_loader
            .load(LaunchRequest::new(realm, raw_nvme), elf)
            .expect("iommu-isolated board admits untrusted binary bus-master driver");
        assert_eq!(binary_drv.app(), raw_nvme);
    }

    #[test]
    fn linux_sim_compositor_renders_deterministic_pixel_snapshots_across_layouts() {
        use badger_abi::TaskStatus;
        use badger_compositor::{
            Chrome, DesktopCompositor, DesktopScene, DesktopTheme, IntentOverlay, NavFocus, Rect,
            SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
        };
        use badger_intent::{IntentLookup, Intents, OpenTaskLookup, OpenTaskRef};
        use badger_workspace::{RailMode, TaskKind, Workspace};

        let mut ws = Workspace::new();
        let _ = ws.open_task(
            TaskKind::Spreadsheet,
            "Budget 2026",
            "Monthly expenses",
            TaskStatus::Idle,
            true,
        );
        let _ = ws.open_task(
            TaskKind::BackgroundJob,
            "Build Badger OS",
            "cargo xtask build",
            TaskStatus::InProgress { done: 3, total: 5 },
            false,
        );
        let _ = ws.open_task(
            TaskKind::BackgroundJob,
            "Export Report",
            "Confirm overwrite?",
            TaskStatus::PendingInput,
            false,
        );

        let engine = Intents::new();
        let mut resolver = OpenTaskLookup::<_, 8>::new(&engine);
        for task in ws.tasks() {
            resolver.add_task(OpenTaskRef::new(
                task.id().raw(),
                task.title(),
                task.status().needs_attention(),
            ));
        }
        let proposals = resolver.resolve("build");
        let pill = StatusTelemetry::new("17:45", "TUE 08 DEC", true, 88);
        let compositor = DesktopCompositor::new();

        let (w, h) = (640u32, 360u32);
        let mut buf = vec![0u32; (w * h) as usize];
        let mut fb = SliceFramebuffer::new(&mut buf, w, h).expect("slice framebuffer");

        // 1. SingleFocus + Expanded Rail + Intent Overlay
        let single_scene = DesktopScene::new(
            &ws,
            IntentOverlay::new(proposals, "build", SearchVisibility::Open, 0),
            Chrome::basic(NavFocus::Typing, pill),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let r1 = compositor.render(&single_scene, &mut fb);
        assert_eq!(r1.dirty(), Some(Rect::new(0, 0, w, h)));
        assert!(r1.metrics().stage().rail().is_some());
        assert!(r1.metrics().stage().split_right_card().is_none());
        let hash_single = fb.checksum();

        // Re-rendering identical scene produces bit-for-bit identical pixel snapshot
        compositor.render(&single_scene, &mut fb);
        assert_eq!(fb.checksum(), hash_single);

        // 2. 2-Slot Split renders two distinct cards and respects explicit Hidden rail mode
        ws.toggle_split().expect("enter 2-slot split");
        ws.set_rail_mode(RailMode::Hidden);
        assert_eq!(ws.rail_mode(), RailMode::Hidden);
        let split_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, pill),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let r2 = compositor.render(&split_scene, &mut fb);
        let right_card = r2
            .metrics()
            .stage()
            .split_right_card()
            .expect("split right card");
        assert_eq!(
            r2.metrics()
                .hit_region(right_card.x() + 4, right_card.y() + 4, false),
            badger_compositor::HitRegion::SplitRightCard
        );
        let hash_split = fb.checksum();
        assert_ne!(hash_split, hash_single);

        // 3. Fullscreen hides chrome/rail and occupies edge-to-edge display
        ws.toggle_fullscreen().expect("enter fullscreen");
        let full_scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(proposals),
            Chrome::basic(NavFocus::Typing, pill),
            DesktopTheme::for_mode(ThemeMode::Dark),
            None,
        );
        let r3 = compositor.render(&full_scene, &mut fb);
        assert!(r3.metrics().stage().rail().is_none());
        assert!(r3.metrics().pill().is_none());
        assert_eq!(r3.metrics().stage().primary_card(), Rect::new(0, 0, w, h));
        assert_ne!(fb.checksum(), hash_split);
    }

    #[test]
    fn linux_sim_compositor_renders_declarative_ui_trees_and_rejects_ungranted_media_surface() {
        use badger_abi::TaskStatus;
        use badger_compositor::{
            AuditedUiTree, Chrome, Color, DesktopCompositor, DesktopScene, DesktopTheme,
            FakeMediaSurface, FakeUiTreeSource, FrozenUiPage, IntentOverlay, NavFocus, RingUiLog,
            SliceFramebuffer, StatusTelemetry, SurfaceGrant, UiAuditEvent, UiFault, UiFrame,
            UiLimits, UiNode, UiTree, UiTreeSource,
        };
        use badger_intent::ProposalList;
        use badger_loader::{IntentManifest, UiSurface};
        use badger_storage::AppId;
        use badger_workspace::{TaskKind, Workspace};

        let mut ws = Workspace::new();
        let camera = ws
            .open_task(
                TaskKind::Note,
                "Camera Note",
                "Live preview",
                TaskStatus::Idle,
                true,
            )
            .expect("open camera task");

        // Loader side: `ui=` in the bundle manifest decides the compositor SurfaceGrant
        let app = AppId::new(77).unwrap();
        let declarative_manifest =
            IntentManifest::parse(app, "version=1\nintent=note.create\nlabel=Cam\n").unwrap();
        let media_manifest =
            IntentManifest::parse(app, "version=1\nintent=note.create\nlabel=Cam\nui=media\n")
                .unwrap();
        assert_eq!(declarative_manifest.ui(), UiSurface::Declarative);
        // Typed mapping loader UiSurface -> compositor SurfaceGrant (no boolean flags)
        let surface_grant = |surface: UiSurface| match surface {
            UiSurface::Declarative => SurfaceGrant::DeclarativeOnly,
            UiSurface::Media => SurfaceGrant::Media,
        };
        let denied_grant = surface_grant(declarative_manifest.least_privilege_grant().ui_surface());
        let media_grant = surface_grant(media_manifest.least_privilege_grant().ui_surface());

        // App side: publishes a tree with a MediaSurface into a frozen page
        let tree = UiTree::empty()
            .with(0, UiNode::heading("Camera").unwrap())
            .unwrap()
            .with(
                0,
                UiNode::MediaSurface {
                    surface_id: 5,
                    width: 160,
                    height: 90,
                },
            )
            .unwrap()
            .with(0, UiNode::action("Capture", 1).unwrap())
            .unwrap();
        let page = FrozenUiPage::freeze(FakeUiTreeSource::new(tree)).unwrap();

        let mut log = RingUiLog::<4>::new();
        let mut denied_src = badger_compositor::ValidatedUiTree::new(
            page.reader(),
            UiLimits::compositor_default(),
            denied_grant,
        );
        let rejected =
            AuditedUiTree::new(&mut denied_src as &mut dyn UiTreeSource, &mut log).ui_tree();
        assert_eq!(rejected, Err(UiFault::MediaSurfaceDenied { surface_id: 5 }));
        let mut media_src = badger_compositor::ValidatedUiTree::new(
            page.reader(),
            UiLimits::compositor_default(),
            media_grant,
        );
        let accepted = AuditedUiTree::new(&mut media_src as &mut dyn UiTreeSource, &mut log)
            .ui_tree()
            .expect("granted media tree");
        assert_eq!(
            log.get(1),
            Some(UiAuditEvent::Accepted { nodes: 3, media: 1 })
        );

        let compositor = DesktopCompositor::new();
        let base = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            Chrome::basic(
                NavFocus::Typing,
                StatusTelemetry::new("09:30", "WED 09 DEC", true, 80),
            ),
            DesktopTheme::calm_light(),
            None,
        );
        let (w, h) = (640u32, 360u32);
        let mut buf = vec![0u32; (w * h) as usize];
        let mut fb = SliceFramebuffer::new(&mut buf, w, h).expect("slice framebuffer");

        compositor.render(&base, &mut fb);
        let hash_plain = fb.checksum();

        let rejected_scene = base.with_ui(UiFrame::from_outcome(camera, &rejected));
        compositor.render(&rejected_scene, &mut fb);
        let hash_rejected = fb.checksum();
        compositor.render(&rejected_scene, &mut fb);
        assert_eq!(
            fb.checksum(),
            hash_rejected,
            "deterministic rejection snapshot"
        );
        assert_ne!(hash_rejected, hash_plain);

        let lime = Color::rgb(0, 255, 0);
        let media = FakeMediaSurface::new(lime, Color::rgb(0, 0, 0), 8);
        let media_scene = base.with_ui(UiFrame::new(camera, Ok(&accepted)).with_media(&media));
        compositor.render(&media_scene, &mut fb);
        let hash_media = fb.checksum();
        assert_ne!(hash_media, hash_rejected);
        assert!(fb.pixels().iter().any(|&px| px == lime.raw()));

        // Rejected frame never shows any media pixels
        compositor.render(&rejected_scene, &mut fb);
        assert!(!fb.pixels().iter().any(|&px| px == lime.raw()));
    }

    #[test]
    fn linux_sim_adr002_content_addressed_projects_projections_and_intent_discovery() {
        use badger_intent::{
            ContentSearchLookup, IntentLookup, Intents, OfflineOnlyLookup, ResolvedAction,
        };
        use badger_storage::{
            AppId, AuditedContentIndex, AuditedContentVault, AuditedProjectPortal,
            AuditedProjectionSink, AutoGcContentVault, CachedContentIndex, CachedTreeVault,
            ChaCha20Poly1305, ContainerArchive, ContentCatalog, ContentIndex, ContentKind,
            ContentRecord, ContentTag, ContentTitle, ContentVault, EntryKind,
            Fat32SafeProjectionSink, GatedProjectPortal, GitTreeObject, MaxSizeBoundedSink,
            PortalProjectionSink, PortalProjectionSource, PrefixFilterMode, PrefixFilteredSink,
            ProjectId, ProjectPortalRegistry, ProjectRights, ProjectTreePortal, ProjectionSource,
            QuotaLimit, RealmContentIndex, RealmId, RealmKey, RealmStorage, RingCatalogLog,
            RingContentLog, RingProjectLog, RingProjectionLog, ScopedPath, StoreContentVault,
            SubtreeScopedPortal, VaultProjectPortal, ZipProjectionSink, ZipProjectionSource,
        };
        use badger_store::{FakeRamDisk, LogStore};

        let pid = ProjectId::new(42).unwrap();
        let realm = RealmId::new(1).unwrap();
        let editor = AppId::new(100).unwrap();
        let p_cargo = ScopedPath::parse("Cargo.toml").unwrap();
        let p_main = ScopedPath::parse("src/main.rs").unwrap();
        let p_git_head = ScopedPath::parse(".git/HEAD").unwrap();

        let mut zip_buf = [0u8; 2048];
        let (snap_root, zip_len) = {
            // 1. ContentVault decorator stack on LogStore: Store -> Cached -> AutoGc -> Audited
            let disk = FakeRamDisk::<64>::new();
            let store = LogStore::<_, 64, 16, 16, 4>::format(disk, 8).unwrap();
            let mut store_vault = StoreContentVault::new(store);
            let mut cached_vault =
                CachedTreeVault::<_, 8>::new(&mut store_vault as &mut dyn ContentVault);
            let mut gc_vault =
                AutoGcContentVault::new(&mut cached_vault as &mut dyn ContentVault, 16);
            let mut vault = AuditedContentVault::new(
                &mut gc_vault as &mut dyn ContentVault,
                RingContentLog::<32>::new(),
            );
            let mut portal =
                VaultProjectPortal::create_empty(&mut vault as &mut dyn ContentVault, pid).unwrap();

            let mut registry = ProjectPortalRegistry::<4>::new();
            let rw_cap = registry
                .issue(pid, realm, editor, ProjectRights::ReadWrite)
                .unwrap();

            {
                let gated = GatedProjectPortal::new(&mut portal, &registry, rw_cap, pid);
                let mut audited = AuditedProjectPortal::new(gated, RingProjectLog::<16>::new());
                audited
                    .write_file(
                        &p_cargo,
                        EntryKind::Blob,
                        b"[package]\nname = \"badger-demo\"\n",
                    )
                    .unwrap();
                audited
                    .write_file(&p_main, EntryKind::Executable, b"fn main() {}\n")
                    .unwrap();
                audited
                    .write_file(&p_git_head, EntryKind::Blob, b"ref: refs/heads/main\n")
                    .unwrap();
                assert_eq!(audited.sink().total(), 3);
            }

            // Snapshot + Git tree object projection
            let snap = portal.snapshot().unwrap();
            let root_tree = portal.vault_mut().get_tree(snap.root_tree()).unwrap();
            let git_tree = GitTreeObject::new(root_tree);
            let mut git_wire = [0u8; 512];
            let glen = git_tree.encode(&mut git_wire).unwrap();
            assert_eq!(
                GitTreeObject::<32>::decode(&git_wire[..glen])
                    .unwrap()
                    .object_id()
                    .unwrap(),
                git_tree.object_id().unwrap()
            );

            // Subtree-scoped portal confines a tool strictly to src/
            {
                let gated = GatedProjectPortal::new(&mut portal, &registry, rw_cap, pid);
                let mut src_only =
                    SubtreeScopedPortal::new(gated, ScopedPath::parse("src").unwrap());
                let mut src_entries = [None; 4];
                let n = src_only.list_entries(&mut src_entries).unwrap();
                assert_eq!(n, 1);
                assert_eq!(src_entries[0].unwrap().path().as_str(), "main.rs");
            }

            // Export excluding .git/ to a real Store-mode ZIP
            let zip_sink = ZipProjectionSink::<8>::new(&mut zip_buf);
            let mut filtered = PrefixFilteredSink::new(zip_sink, ".git", PrefixFilterMode::Exclude);
            PortalProjectionSource::<_, 16, 512>::new(&mut portal)
                .drive(&mut filtered)
                .unwrap();
            (snap.root_tree(), filtered.inner().bytes_written())
        };

        // Re-import ZIP into a fresh Store-backed project with FAT32 + budget guards
        {
            let dst_disk = FakeRamDisk::<64>::new();
            let dst_store = LogStore::<_, 64, 16, 16, 4>::format(dst_disk, 8).unwrap();
            let mut dst_portal =
                VaultProjectPortal::create_empty(StoreContentVault::new(dst_store), pid).unwrap();
            let sink = PortalProjectionSink::new(&mut dst_portal, true);
            let mut guarded = AuditedProjectionSink::new(
                Fat32SafeProjectionSink::new(MaxSizeBoundedSink::new(sink, 8, 1024)),
                RingProjectionLog::<8>::new(),
            );
            assert_eq!(
                ZipProjectionSource::new(&zip_buf[..zip_len])
                    .drive(&mut guarded)
                    .unwrap(),
                2
            );
            assert_eq!(guarded.log().total(), 2);
        }

        // 2. Folder-free end-user discovery via encrypted RealmContentIndex + ContentSearchLookup
        let loaded_catalog: ContentCatalog = {
            let idx_disk = FakeRamDisk::<64>::new();
            let idx_store = LogStore::<_, 64, 16, 16, 4>::format(idx_disk, 8).unwrap();
            let (mut svc, owner) = RealmStorage::<_, _, 4, 8, 8, 8, 1024, 1600>::bootstrap(
                idx_store,
                ChaCha20Poly1305::new(),
                99,
            );
            svc.create_realm(&owner, realm, QuotaLimit::new(4096, 32))
                .unwrap();
            let rcap = svc
                .unlock_realm(realm, RealmKey::from_bytes([0x5A; 32]).unwrap())
                .unwrap();
            let mut bundle = ContainerArchive::<8, 1024>::new();
            bundle
                .put(ScopedPath::parse("bin/shell.elf").unwrap(), b"ELF")
                .unwrap();
            let receipt = svc
                .install_package(&rcap, editor, 1, &bundle, QuotaLimit::new(2048, 16))
                .unwrap();

            let mut idx = AuditedContentIndex::new(
                CachedContentIndex::new(
                    RealmContentIndex::new(&mut svc, receipt.data_cap()).unwrap(),
                ),
                RingCatalogLog::<8>::new(),
            );
            idx.upsert(
                ContentRecord::new(
                    snap_root,
                    ContentKind::Project,
                    ContentTitle::parse("Badger Demo").unwrap(),
                )
                .with_tag(ContentTag::parse("rust").unwrap())
                .unwrap()
                .with_tag(ContentTag::parse("github").unwrap())
                .unwrap(),
            )
            .unwrap();
            idx.load().unwrap()
        };

        let engine = Intents::new();
        let resolver = OfflineOnlyLookup::new(ContentSearchLookup::new(&engine, &loaded_catalog));
        let proposals = resolver.resolve("github");
        let top = proposals.top().expect("project proposal");
        assert!(matches!(
            top.action(),
            ResolvedAction::OpenContent { hash, kind: ContentKind::Project, .. } if hash == snap_root
        ));
    }

    #[test]
    fn linux_sim_adr005_stateless_intent_dispatch_focus_preservation_and_domain_isolation() {
        use badger_intent::{
            AuditedRoute, DispatchFault, DispatchOutcome, DomainIsolatedRoute, FakeIntentRoute,
            FakeSystemAction, FixedStr, FocusDisposition, FocusPreservedRoute, FollowUpState,
            IntentKind, IntentRequest, IntentRoute, Intents, OfflineOnlyRoute, OpenTaskLookup,
            OpenTaskRef, QuickAction, QuickActionLookup, ResolvedAction, RingDispatchLog,
            StatelessIntentSurface, TargetAppKind,
        };

        let engine = Intents::new();
        let mut with_tasks = OpenTaskLookup::<_, 4>::new(&engine);
        with_tasks.add_task(OpenTaskRef::new(9, "Budget Q4", false));
        let resolver = QuickActionLookup::new(with_tasks);

        let mut fake_route = FakeIntentRoute::new();
        let mut system_action = FakeSystemAction::new();
        let mut audit_log = RingDispatchLog::<16>::new();

        // 1. One-shot quick system action preserves focus without invoking the app dispatcher.
        {
            let mut focus = FocusPreservedRoute::new(
                &mut fake_route as &mut dyn IntentRoute,
                &mut system_action,
            );
            let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
            let mut isolated =
                DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
            let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
            let mut surface = StatelessIntentSurface::new(&resolver, audited);

            let quick = surface.submit("dark mode", 0).unwrap();
            assert_eq!(quick.focus_disposition(), FocusDisposition::PreserveFocus);
            assert!(matches!(
                quick,
                DispatchOutcome::QuickActionConfirmed {
                    action: QuickAction::ToggleDarkMode,
                    ..
                }
            ));
        }
        assert_eq!(fake_route.dispatched_count(), 0);

        // 2. App-opening intent dispatches to its dedicated Calculator target with query payload.
        {
            let mut focus = FocusPreservedRoute::new(
                &mut fake_route as &mut dyn IntentRoute,
                &mut system_action,
            );
            let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
            let mut isolated =
                DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
            let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
            let mut surface = StatelessIntentSurface::new(&resolver, audited);

            let calc = surface.submit("42 * 13", 0).unwrap();
            assert_eq!(calc.focus_disposition(), FocusDisposition::FocusApp);
            assert_eq!(
                calc,
                DispatchOutcome::AppTaskOpened {
                    task_id: 1,
                    target: TargetAppKind::Calculator,
                    follow_up: FollowUpState::Settled,
                }
            );
        }
        assert_eq!(fake_route.last_query(), "42 * 13");

        {
            let mut focus = FocusPreservedRoute::new(
                &mut fake_route as &mut dyn IntentRoute,
                &mut system_action,
            );
            let mut offline = OfflineOnlyRoute::new(&mut focus as &mut dyn IntentRoute);
            let mut isolated =
                DomainIsolatedRoute::<_, 8>::new(&mut offline as &mut dyn IntentRoute);
            let audited = AuditedRoute::new(&mut isolated as &mut dyn IntentRoute, &mut audit_log);
            let mut surface = StatelessIntentSurface::new(&resolver, audited);

            // 3. Settings intent signals follow-up input via FollowUpState::PendingInput.
            let settings = surface.submit("settings", 0).unwrap();
            assert_eq!(
                settings,
                DispatchOutcome::AppTaskOpened {
                    task_id: 2,
                    target: TargetAppKind::Settings,
                    follow_up: FollowUpState::PendingInput,
                }
            );

            // 4. Open task switching focuses the existing task directly.
            let switched = surface.submit("budget", 0).unwrap();
            assert_eq!(
                switched,
                DispatchOutcome::ExistingTaskFocused { task_id: 9 }
            );

            // 5. OfflineOnlyRoute rejects external WebSearch dispatch.
            let blocked = surface.submit("Rezept Pfannkuchen", 0).unwrap_err();
            assert_eq!(blocked, DispatchFault::OfflinePolicyBlocked);

            // 6. DomainIsolatedRoute rejects a catch-all cross-domain app.
            let app_calc = IntentRequest::new(
                ResolvedAction::LaunchApp {
                    app_id: 500,
                    intent: IntentKind::CalculatorOpen,
                    label: FixedStr::from_str_truncating("PocketCalc"),
                },
                "7 * 8",
            );
            assert!(surface.dispatch_request(app_calc).is_ok());

            let catch_all_attempt = IntentRequest::new(
                ResolvedAction::LaunchApp {
                    app_id: 500,
                    intent: IntentKind::SystemSettings,
                    label: FixedStr::from_str_truncating("CatchAllOutput"),
                },
                "wifi password",
            );
            assert_eq!(
                surface.dispatch_request(catch_all_attempt),
                Err(DispatchFault::CrossDomainCatchAllForbidden { app_id: 500 })
            );
        }

        // 7. Audit log captured all 7 dispatch attempts.
        assert_eq!(audit_log.total(), 7);
    }

    #[test]
    fn x86_64_adapter_runs_unmodified_badger_core_microkernel_with_pcid_iommu_and_uefi_esp() {
        use badger_abi::WireFrame;
        use badger_core::{
            AsidCompensatedPlatform, CounterFrequency, DmaAccess, DmaStreamId,
            DriverAdmissionPolicy, HardwareSubstrate, IoVirtualPage, IommuMapping, Kernel,
            Microkernel, PageAccess, Platform, TaskBootstrap, TlbDiscipline,
        };
        use badger_x86_64::{
            ApicIrqChip, ApicTimer, AuditedX86Iommu, AuditedX86Platform, BootableUefiDisk,
            CanonicalContextBank, CountedContextBank, CountedIrqChip, CountedMmu, EspImageSource,
            FakeMmioBus, FakeTlbFence, FakeTsc, FakeX86CpuControl, IommuEnforcedPlatform,
            IommuVendor, MonotonicTsc, RingTrapQueue, SafeApicIrqChip, SafeX86Mmu,
            VendorTaggedIommu, X86ContextBank, X86Iommu, X86Mmu, X86PageTable, X86SyscallAbi,
            X86TrapFrame, X86TrapVector, X86_64Cpu, X86_64Platform,
        };

        let mut page_table_pool = [X86PageTable::empty(); 16];
        let mmu = CountedMmu::new(SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
            FakeTlbFence::new(),
            0x0010_0000,
            &mut page_table_pool,
        )));
        let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
        apic.initialize();
        let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
        let freq = CounterFrequency::new(1_000_000).unwrap();
        let timer = ApicTimer::new(
            FakeMmioBus::<256>::new(),
            MonotonicTsc::new(FakeTsc::new(0), 0),
            freq,
            0,
        );
        let contexts =
            CountedContextBank::new(CanonicalContextBank::new(X86ContextBank::<16>::new()));
        let substrate = HardwareSubstrate::with_contexts(mmu, irq_chip, timer, contexts);
        let iommu = AuditedX86Iommu::<_, 16>::new(VendorTaggedIommu::new(
            X86Iommu::<32>::new(),
            IommuVendor::IntelVtd,
        ));
        let cpu = X86_64Cpu::classic_pc_vtd(FakeX86CpuControl::new());

        let mut traps = RingTrapQueue::<16>::new();
        let dom = DomainId::new(2);
        let wire = WireFrame::from_raw([10, 20, 30, 40, 50, 60], 0, 0);
        let mut trap_frame = X86TrapFrame::user_initial(0x0040_0000, 0x0080_0000);
        trap_frame.rdi = wire.words()[0];
        trap_frame.rsi = wire.words()[1];
        trap_frame.rdx = wire.words()[2];
        trap_frame.r8 = wire.words()[3];
        trap_frame.r9 = wire.words()[4];
        trap_frame.r10 = wire.words()[5];
        trap_frame.rax = wire.control_reg();
        trap_frame.r12 = wire.slots_reg();
        let syscall_event = X86TrapVector::Syscall.to_kernel_event(&trap_frame);
        assert!(traps.push(syscall_event));

        let mut raw_platform = X86_64Platform::new(cpu, traps, substrate, iommu);
        let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
        let mut audited_platform =
            AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
        let mut platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
        assert_eq!(
            platform.capabilities().tlb_discipline(),
            TlbDiscipline::HardwareTagged
        );
        assert_eq!(
            platform.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );

        // Exercise 4-level W^X paging + PCID + Ring-3 spawn + Intel VT-d IOMMU intents.
        let page = VirtualPage::from_aligned(0x0040_0000).unwrap();
        let frame = FrameAddress::from_aligned(0x0020_0000).unwrap();
        platform
            .apply(KernelIntent::SpawnTask(
                TaskBootstrap::new(dom, 0x0040_0000, 0x0080_0000, 99).unwrap(),
            ))
            .unwrap();
        platform.apply(KernelIntent::ActivateDomain(dom)).unwrap();
        platform
            .apply(KernelIntent::MapPage {
                domain: dom,
                page,
                frame,
                access: PageAccess::ReadExecute,
            })
            .unwrap();

        let stream = DmaStreamId::new(0x0010);
        let iova = IoVirtualPage::from_aligned(0x2000_0000).unwrap();
        platform
            .apply(KernelIntent::MapIommu(IommuMapping::new(
                stream,
                iova,
                frame,
                DmaAccess::DeviceReadWrite,
            )))
            .unwrap();
        platform
            .apply(KernelIntent::PurgeIommuStream(stream))
            .unwrap();

        // Boot unmodified badger-core Microkernel on the x86_64 Platform!
        let mut console = FakeConsole::<512>::new();
        let _live = Microkernel::new(platform).boot(&mut console);
        let boot_log = console.text().unwrap();
        assert!(boot_log.contains("[x86_64] Architecture: x86_64 Long Mode"));
        assert!(boot_log.contains("Intel VT-d (DMAR)"));

        // Verify ABI round-trip matches WireFrame bit-for-bit.
        assert_eq!(
            X86SyscallAbi::from_frame(&trap_frame).to_payload().words(),
            wire.words()
        );

        // Verify UEFI MBR-partitioned FAT32 ESP image generation for Classic PC / VirtualBox boot.
        let esp = BootableUefiDisk::compact(b"MZ\x90\x00BADGER-X86_64");
        let mut img = vec![0u8; esp.image_bytes()];
        let written = esp.write_into(&mut img).unwrap();
        assert_eq!(written, img.len());
    }

    /// Shared deterministic ACPI table synthesizer populating `FakeAcpiMemory` with valid
    /// checksummed `RSDP v2`, `XSDT`, `MADT`, and `DMAR` tables for `x86_64` host tests.
    struct FakeAcpiRom {
        memory: badger_x86_64::FakeAcpiMemory<4096>,
    }

    impl FakeAcpiRom {
        const fn new(base_phys: u64) -> Self {
            Self {
                memory: badger_x86_64::FakeAcpiMemory::new(base_phys),
            }
        }

        const fn memory(&self) -> &badger_x86_64::FakeAcpiMemory<4096> {
            &self.memory
        }

        fn write_rsdp(&mut self, phys: u64, xsdt_phys: u64) {
            use badger_x86_64::{AcpiChecksum, RSDP_SIGNATURE, RSDP_V1_LEN, RSDP_V2_LEN};
            let mut raw = [0u8; RSDP_V2_LEN];
            raw[0..8].copy_from_slice(&RSDP_SIGNATURE);
            raw[9..15].copy_from_slice(b"BADGER");
            raw[15] = 2;
            raw[8] = AcpiChecksum::of_bytes(&raw[..RSDP_V1_LEN]).complement();
            raw[20..24].copy_from_slice(&(RSDP_V2_LEN as u32).to_le_bytes());
            raw[24..32].copy_from_slice(&xsdt_phys.to_le_bytes());
            raw[32] = AcpiChecksum::of_bytes(&raw).complement();
            self.memory.write_bytes(phys, &raw).unwrap();
        }

        fn write_sdt(&mut self, phys: u64, sig: [u8; 4], rev: u8, body: &[u8]) {
            use badger_x86_64::{AcpiChecksum, SDT_HEADER_LEN};
            let total = SDT_HEADER_LEN + body.len();
            let mut hdr = [0u8; SDT_HEADER_LEN];
            hdr[0..4].copy_from_slice(&sig);
            hdr[4..8].copy_from_slice(&(total as u32).to_le_bytes());
            hdr[8] = rev;
            hdr[10..16].copy_from_slice(b"BADGER");
            let h_sum = AcpiChecksum::of_bytes(&hdr).complement();
            let b_sum = AcpiChecksum::of_bytes(body).complement();
            hdr[9] = h_sum.wrapping_add(b_sum);
            self.memory.write_bytes(phys, &hdr).unwrap();
            self.memory
                .write_bytes(phys + SDT_HEADER_LEN as u64, body)
                .unwrap();
        }
    }

    #[test]
    fn x86_64_uefi_acpi_discovery_boots_microkernel_and_renders_gop_desktop_snapshot() {
        use badger_abi::TaskStatus;
        use badger_compositor::{
            Chrome, DesktopCompositor, DesktopScene, DesktopTheme, Framebuffer, IntentOverlay,
            NavFocus, Rect, SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
        };
        use badger_core::{
            AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy, HardwareSubstrate,
            Kernel, Microkernel, Platform, TlbDiscipline,
        };
        use badger_intent::{IntentLookup, Intents};
        use badger_workspace::{TaskKind, Workspace};
        use badger_x86_64::{
            AcpiAuditEvent, AcpiDiscovery, AcpiTables, ApicIrqChip, ApicTimer, AuditedAcpi,
            AuditedX86Platform, BgrSwizzledFramebuffer, BoundedAcpiMemory, ChecksumVerifiedAcpi,
            ClippedGopFramebuffer, CountedGopFramebuffer, CountedIrqChip, FakeMmioBus,
            FakeTlbFence, FakeTsc, FakeX86CpuControl, GopFramebuffer, GopPixelFormat,
            GopSnapshotHash, IoApicDescriptor, IommuEnforcedPlatform, IommuUnit, IommuVendor,
            MonotonicTsc, RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, UefiBoot, UefiFramebuffer,
            UefiMemoryKind, UefiMemoryRegion, VendorTaggedIommu, X86ContextBank, X86Iommu, X86Mmu,
            X86PageTable, X86_64Cpu, X86_64Platform, DMAR_SIGNATURE, MADT_SIGNATURE,
            XSDT_SIGNATURE,
        };

        // 1. Synthesize real checksummed RSDP v2 -> XSDT -> MADT + DMAR tables in FakeAcpiRom.
        let acpi_base = 0x000E_0000u64;
        let rsdp_phys = acpi_base;
        let xsdt_phys = acpi_base + 0x100;
        let madt_phys = acpi_base + 0x200;
        let dmar_phys = acpi_base + 0x400;

        let mut fw = FakeAcpiRom::new(acpi_base);
        fw.write_rsdp(rsdp_phys, xsdt_phys);

        let mut xsdt_entries = [0u8; 16];
        xsdt_entries[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_entries[8..16].copy_from_slice(&dmar_phys.to_le_bytes());
        fw.write_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_entries);

        // MADT: LAPIC 0xFEE0_0000, 4 enabled CPUs, I/O APIC 0xFEC0_0000 (GSI 0), ISA IRQ0 -> GSI2.
        let mut madt = [0u8; 8 + 4 * 8 + 12 + 10];
        madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        madt[4..8].copy_from_slice(&1u32.to_le_bytes());
        for cpu in 0..4usize {
            let off = 8 + cpu * 8;
            madt[off] = 0; // Processor Local APIC
            madt[off + 1] = 8;
            madt[off + 2] = cpu as u8;
            madt[off + 3] = cpu as u8;
            madt[off + 4..off + 8].copy_from_slice(&1u32.to_le_bytes());
        }
        let ioapic_off = 8 + 4 * 8;
        madt[ioapic_off] = 1; // I/O APIC
        madt[ioapic_off + 1] = 12;
        madt[ioapic_off + 2] = 0;
        madt[ioapic_off + 4..ioapic_off + 8].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
        madt[ioapic_off + 8..ioapic_off + 12].copy_from_slice(&0u32.to_le_bytes());
        let ov_off = ioapic_off + 12;
        madt[ov_off] = 2; // Interrupt Source Override
        madt[ov_off + 1] = 10;
        madt[ov_off + 2] = 0; // ISA bus
        madt[ov_off + 3] = 0; // IRQ 0 (PIT)
        madt[ov_off + 4..ov_off + 8].copy_from_slice(&2u32.to_le_bytes()); // GSI 2
        madt[ov_off + 8..ov_off + 10].copy_from_slice(&0b0101u16.to_le_bytes());
        fw.write_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

        // DMAR: Intel VT-d DRHD at 0xFED9_0000 (PCI segment 0).
        let mut dmar = [0u8; 12 + 16];
        dmar[0] = 38;
        dmar[12..14].copy_from_slice(&0u16.to_le_bytes());
        dmar[14..16].copy_from_slice(&16u16.to_le_bytes());
        dmar[18..20].copy_from_slice(&0u16.to_le_bytes());
        dmar[20..28].copy_from_slice(&0xFED9_0000u64.to_le_bytes());
        fw.write_sdt(dmar_phys, DMAR_SIGNATURE, 1, &dmar);

        // 2. Build UEFI handoff descriptor with non-trivial GOP row stride (352 > 320).
        let gop_info =
            UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Bgrx8888);
        let boot_info =
            UefiBoot::<4>::new(rsdp_phys, Some(gop_info)).with_region(UefiMemoryRegion::new(
                FrameAddress::from_aligned(0x0010_0000).unwrap(),
                512,
                UefiMemoryKind::ConventionalRam,
            ));

        // 3. Discover AcpiBoardTopology through Bounded + ChecksumVerified + Audited decorators.
        let bounded = BoundedAcpiMemory::new(fw.memory(), acpi_base, acpi_base + 4096);
        let verified = ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded), &bounded);
        let mut audited = AuditedAcpi::<_, 4>::new(verified);
        let topology = audited.discover(boot_info.rsdp_phys()).unwrap();

        assert_eq!(topology.local_apic_phys(), 0xFEE0_0000);
        assert_eq!(topology.processor_count(), 4);
        assert_eq!(
            topology.primary_io_apic(),
            Some(IoApicDescriptor::new(0, 0xFEC0_0000, 0))
        );
        assert_eq!(topology.resolve_isa_gsi(0), 2);
        assert_eq!(
            topology.primary_iommu(),
            Some(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
        );
        assert_eq!(
            audited.event(0),
            Some(AcpiAuditEvent::Discovered {
                rsdp_phys,
                local_apic_phys: 0xFEE0_0000,
                io_apic_count: 1,
                iommu_count: 1,
            })
        );

        // 4. Initialize X86_64Platform from AcpiBoardTopology and boot unmodified Microkernel.
        let mut page_table_pool = [X86PageTable::empty(); 16];
        let mmu = SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
            FakeTlbFence::new(),
            0x0010_0000,
            &mut page_table_pool,
        ));
        let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
        apic.initialize();
        let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
        let timer = ApicTimer::new(
            FakeMmioBus::<256>::new(),
            MonotonicTsc::new(FakeTsc::new(0), 0),
            CounterFrequency::new(1_000_000).unwrap(),
            0,
        );
        let substrate =
            HardwareSubstrate::with_contexts(mmu, irq_chip, timer, X86ContextBank::<16>::new());
        let iommu = VendorTaggedIommu::new(
            X86Iommu::<32>::new(),
            topology.iommu_vendor().expect("DMAR IOMMU vendor"),
        );
        let cpu = X86_64Cpu::from_acpi_topology(FakeX86CpuControl::new(), 12, &topology);
        let mut raw_platform =
            X86_64Platform::new(cpu, RingTrapQueue::<16>::new(), substrate, iommu);
        let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
        let mut audited_platform =
            AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
        let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
        assert_eq!(
            platform.capabilities().tlb_discipline(),
            TlbDiscipline::HardwareTagged
        );
        assert_eq!(
            platform.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );

        let mut console = FakeConsole::<512>::new();
        let _live = Microkernel::new(platform).boot(&mut console);
        let log = console.text().unwrap();
        assert!(log.contains("[x86_64] Architecture: x86_64 Long Mode"));
        assert!(log.contains("Intel VT-d (DMAR)"));

        // 5. Render a complete DesktopScene (badger-workspace + badger-intent + badger-compositor)
        //    through the UEFI GOP framebuffer adapter + decorators and verify pixel snapshots.
        let mut workspace = Workspace::new();
        workspace
            .open_task(
                TaskKind::Spreadsheet,
                "Budget 2026",
                "Offline",
                TaskStatus::Idle,
                true,
            )
            .unwrap();
        workspace
            .open_task(
                TaskKind::BackgroundJob,
                "Backup Sync",
                "Step 3/5",
                TaskStatus::InProgress { done: 3, total: 5 },
                false,
            )
            .unwrap();
        let engine = Intents::new();
        let proposals = engine.resolve("neue tabelle");
        let scene = DesktopScene::new(
            &workspace,
            IntentOverlay::new(proposals, "neue tabelle", SearchVisibility::Open, 0),
            Chrome::basic(
                NavFocus::Typing,
                StatusTelemetry::new("10:15", "UEFI GOP", true, 92),
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let compositor = DesktopCompositor::new();

        // Reference tight-stride SliceFramebuffer render.
        let mut ref_pixels = vec![0u32; 320 * 200];
        let mut ref_fb = SliceFramebuffer::new(&mut ref_pixels, 320, 200).unwrap();
        compositor.render(&scene, &mut ref_fb);
        let ref_hash = GopSnapshotHash::of_framebuffer(&ref_fb);

        // Strided UEFI GOP Bgrx8888 render with sentinel padding + Clipped + Counted decorators.
        let sentinel = 0xCAFE_BABEu32;
        let mut bgrx_pixels = vec![sentinel; 352 * 200];
        let mut raw_gop =
            GopFramebuffer::new(boot_info.framebuffer().unwrap(), &mut bgrx_pixels).unwrap();
        let (pixels_written, rects_filled) = {
            let mut clipped = ClippedGopFramebuffer::new(
                &mut raw_gop as &mut dyn badger_compositor::Framebuffer,
                Rect::new(0, 0, 320, 200),
            );
            let mut counted =
                CountedGopFramebuffer::new(&mut clipped as &mut dyn badger_compositor::Framebuffer);
            compositor.render(&scene, &mut counted);
            (counted.pixels_written(), counted.rects_filled())
        };
        assert!(pixels_written > 0 || rects_filled > 0);
        assert_eq!(raw_gop.snapshot_hash(), ref_hash);
        // Verify stride padding columns [320..352) were never corrupted.
        for y in 0..200usize {
            for pad_x in 320..352usize {
                assert_eq!(raw_gop.pixels()[y * 352 + pad_x], sentinel);
            }
        }

        // UEFI GOP Rgbx8888 render through BgrSwizzledFramebuffer produces identical logical snapshot.
        let rgbx_info =
            UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Rgbx8888);
        let mut rgbx_pixels = vec![0u32; 352 * 200];
        let mut swizzled =
            BgrSwizzledFramebuffer::new(GopFramebuffer::new(rgbx_info, &mut rgbx_pixels).unwrap());
        compositor.render(&scene, &mut swizzled);
        assert_eq!(GopSnapshotHash::of_framebuffer(&swizzled), ref_hash);
        // Logical pixel equals reference, while raw hardware word is R↔B swizzled.
        let sample = ref_fb.get_pixel(10, 10);
        assert_eq!(swizzled.get_pixel(10, 10), sample);
        assert_eq!(
            swizzled.inner().get_pixel(10, 10).raw(),
            badger_x86_64::SwizzledColor::new(sample).swapped().raw()
        );
    }

    #[test]
    fn x86_64_full_uefi_boot_chain_from_firmware_exit_boot_services_to_gop_desktop_snapshot() {
        use badger_abi::TaskStatus;
        use badger_compositor::{
            Chrome, DesktopCompositor, DesktopScene, DesktopTheme, IntentOverlay, NavFocus, Rect,
            SearchVisibility, SliceFramebuffer, StatusTelemetry, ThemeMode,
        };
        use badger_core::{
            AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy, HardwareSubstrate,
            Kernel, Microkernel, Platform, TlbDiscipline,
        };
        use badger_intent::{IntentLookup, Intents};
        use badger_workspace::{TaskKind, Workspace};
        use badger_x86_64::{
            AcpiDiscovery, AcpiTables, ApicIrqChip, ApicTimer, AuditedAcpi, AuditedUefiBoot,
            AuditedX86Platform, BootServicesState, BoundedAcpiMemory, ChecksumVerifiedAcpi,
            ClippedGopFramebuffer, CountedGopFramebuffer, CountedIrqChip, ExitBootServicesStatus,
            FakeMmioBus, FakeTlbFence, FakeTsc, FakeUefiFirmware, FakeX86CpuControl,
            GopFramebuffer, GopModeDescriptor, GopModeList, GopPixelFormat, GopSnapshotHash,
            IommuEnforcedPlatform, IommuUnit, IommuVendor, MonotonicTsc, PreferredResolutionGop,
            RawUefiMemoryDescriptor, RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, UefiBoot,
            UefiBootAuditEvent, UefiBootSequence, UefiBootStage, UefiFirmware, UefiFramebuffer,
            UefiMapKey, UefiMemoryKind, UefiMemoryMap, UefiMemoryType, ValidatedAcpiHandoff,
            VendorTaggedIommu, X86ContextBank, X86Iommu, X86Mmu, X86PageTable, X86_64Cpu,
            X86_64Platform, DMAR_SIGNATURE, MADT_SIGNATURE, XSDT_SIGNATURE,
        };

        // 1. Synthesize RSDP v2 -> XSDT -> MADT (2 CPUs + I/O APIC) + DMAR (Intel VT-d).
        let acpi_base = 0x000E_0000u64;
        let rsdp_phys = acpi_base;
        let xsdt_phys = acpi_base + 0x100;
        let madt_phys = acpi_base + 0x200;
        let dmar_phys = acpi_base + 0x400;

        let mut rom = FakeAcpiRom::new(acpi_base);
        rom.write_rsdp(rsdp_phys, xsdt_phys);
        let mut xsdt_entries = [0u8; 16];
        xsdt_entries[0..8].copy_from_slice(&madt_phys.to_le_bytes());
        xsdt_entries[8..16].copy_from_slice(&dmar_phys.to_le_bytes());
        rom.write_sdt(xsdt_phys, XSDT_SIGNATURE, 1, &xsdt_entries);

        let mut madt = [0u8; 8 + 2 * 8 + 12];
        madt[0..4].copy_from_slice(&0xFEE0_0000u32.to_le_bytes());
        madt[4..8].copy_from_slice(&1u32.to_le_bytes());
        for cpu in 0..2usize {
            let off = 8 + cpu * 8;
            madt[off] = 0;
            madt[off + 1] = 8;
            madt[off + 2] = cpu as u8;
            madt[off + 3] = cpu as u8;
            madt[off + 4..off + 8].copy_from_slice(&1u32.to_le_bytes());
        }
        let ioapic_off = 8 + 2 * 8;
        madt[ioapic_off] = 1;
        madt[ioapic_off + 1] = 12;
        madt[ioapic_off + 4..ioapic_off + 8].copy_from_slice(&0xFEC0_0000u32.to_le_bytes());
        rom.write_sdt(madt_phys, MADT_SIGNATURE, 4, &madt);

        let mut dmar = [0u8; 12 + 16];
        dmar[0] = 38;
        dmar[14..16].copy_from_slice(&16u16.to_le_bytes());
        dmar[20..28].copy_from_slice(&0xFED9_0000u64.to_le_bytes());
        rom.write_sdt(dmar_phys, DMAR_SIGNATURE, 1, &dmar);

        // 2. Configure FakeUefiFirmware with multiple GOP modes, UEFI memory map & 2 stale MapKey retries.
        let gop_modes = GopModeList::empty()
            .with_mode(GopModeDescriptor::new(
                0,
                UefiFramebuffer::with_format(0xE000_0000, 640, 480, 640, GopPixelFormat::Rgbx8888),
            ))
            .with_mode(GopModeDescriptor::new(
                1,
                UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Rgbx8888),
            ))
            .with_mode(GopModeDescriptor::new(
                2,
                UefiFramebuffer::with_format(0xE000_0000, 320, 200, 352, GopPixelFormat::Bgrx8888),
            ));

        let mem_map = UefiMemoryMap::empty(UefiMapKey::new(100))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::ConventionalMemory,
                0x0010_0000,
                512,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::BootServicesData,
                0x0040_0000,
                128,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::AcpiReclaimMemory,
                acpi_base,
                4,
                0,
            ))
            .with_descriptor(RawUefiMemoryDescriptor::new(
                UefiMemoryType::MemoryMappedIo,
                0xFEE0_0000,
                1,
                0,
            ));

        let mut fk_fw = FakeUefiFirmware::new(rsdp_phys, gop_modes, mem_map).with_stale_exits(2);
        let bounded_acpi = BoundedAcpiMemory::new(rom.memory(), acpi_base, acpi_base + 4096);

        // 3. Compose PreferredResolutionGop -> ValidatedAcpiHandoff -> AuditedUefiBoot -> UefiBootStage flat (`R15`).
        let (boot_info, event_4, event_8) = {
            let mut preferred =
                PreferredResolutionGop::new(&mut fk_fw as &mut dyn UefiFirmware, 320, 200);
            let mut validated =
                ValidatedAcpiHandoff::new(&mut preferred as &mut dyn UefiFirmware, &bounded_acpi);
            let mut audited =
                AuditedUefiBoot::<_, 16>::new(&mut validated as &mut dyn UefiFirmware);
            let mut loader = UefiBootStage::desktop(&mut audited as &mut dyn UefiFirmware);
            let info: UefiBoot<16> = loader.prepare_handoff().unwrap();
            (info, audited.event(4), audited.event(8))
        };

        // Verify loader selected the 320x200 Bgrx8888 mode, normalized memory, and retried ExitBootServices.
        let fb_info = boot_info.framebuffer().expect("desktop GOP handoff");
        assert_eq!(fb_info.width(), 320);
        assert_eq!(fb_info.height(), 200);
        assert_eq!(fb_info.stride_pixels(), 352);
        assert_eq!(fb_info.format(), GopPixelFormat::Bgrx8888);
        assert_eq!(boot_info.conventional_pages(), 640);
        assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::AcpiTable), 4);
        assert_eq!(boot_info.pages_of_kind(UefiMemoryKind::Reserved), 1);

        assert_eq!(fk_fw.state(), BootServicesState::Exited);
        assert_eq!(fk_fw.exit_attempts(), 3);
        assert_eq!(
            event_4,
            Some(UefiBootAuditEvent::ExitBootServicesAttempt {
                map_key: 100,
                status: ExitBootServicesStatus::StaleMapKey,
            })
        );
        assert_eq!(
            event_8,
            Some(UefiBootAuditEvent::ExitBootServicesAttempt {
                map_key: 102,
                status: ExitBootServicesStatus::Exited,
            })
        );

        // Verify ADR-005 headless loader produces graphics-free handoff.
        let headless_fw = FakeUefiFirmware::from_parts(Some(rsdp_phys), None, Some(mem_map), 10, 0);
        let headless_info: UefiBoot<16> =
            UefiBootStage::headless(ValidatedAcpiHandoff::new(headless_fw, &bounded_acpi))
                .prepare_handoff()
                .unwrap();
        assert_eq!(headless_info.framebuffer(), None);

        // 4. UefiBoot -> AcpiBoardTopology -> X86_64Platform -> unmodified Microkernel.
        let verified_acpi =
            ChecksumVerifiedAcpi::new(AcpiTables::new(&bounded_acpi), &bounded_acpi);
        let mut audited_acpi = AuditedAcpi::<_, 4>::new(verified_acpi);
        let topology = audited_acpi.discover(boot_info.rsdp_phys()).unwrap();
        assert_eq!(topology.processor_count(), 2);
        assert_eq!(
            topology.primary_iommu(),
            Some(IommuUnit::new(IommuVendor::IntelVtd, 0xFED9_0000, 0))
        );

        let mut page_table_pool = [X86PageTable::empty(); 16];
        let mmu = SafeX86Mmu::new(X86Mmu::<FakeTlbFence, 8>::new(
            FakeTlbFence::new(),
            0x0010_0000,
            &mut page_table_pool,
        ));
        let mut apic = ApicIrqChip::new(FakeMmioBus::<256>::new(), FakeMmioBus::<64>::new());
        apic.initialize();
        let irq_chip = CountedIrqChip::new(SafeApicIrqChip::new(apic));
        let timer = ApicTimer::new(
            FakeMmioBus::<256>::new(),
            MonotonicTsc::new(FakeTsc::new(0), 0),
            CounterFrequency::new(1_000_000).unwrap(),
            0,
        );
        let substrate =
            HardwareSubstrate::with_contexts(mmu, irq_chip, timer, X86ContextBank::<16>::new());
        let iommu = VendorTaggedIommu::new(
            X86Iommu::<32>::new(),
            topology.iommu_vendor().expect("Intel VT-d vendor"),
        );
        let cpu = X86_64Cpu::from_acpi_topology(FakeX86CpuControl::new(), 12, &topology);
        let mut raw_platform =
            X86_64Platform::new(cpu, RingTrapQueue::<16>::new(), substrate, iommu);
        let mut iommu_platform = IommuEnforcedPlatform::new(&mut raw_platform as &mut dyn Platform);
        let mut audited_platform =
            AuditedX86Platform::new(&mut iommu_platform as &mut dyn Platform);
        let platform = AsidCompensatedPlatform::new(&mut audited_platform as &mut dyn Platform);
        assert_eq!(
            platform.capabilities().tlb_discipline(),
            TlbDiscipline::HardwareTagged
        );
        assert_eq!(
            platform.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::UntrustedBinariesIsolatedByIommu
        );

        let mut console = FakeConsole::<512>::new();
        let _live = Microkernel::new(platform).boot(&mut console);
        let boot_log = console.text().unwrap();
        assert!(boot_log.contains("[x86_64] Architecture: x86_64 Long Mode"));
        assert!(boot_log.contains("Intel VT-d (DMAR)"));

        // 5. Render full DesktopScene through GopFramebuffer and assert pixel snapshot equality.
        let mut workspace = Workspace::new();
        workspace
            .open_task(
                TaskKind::Note,
                "UEFI Boot Verified",
                "Offline",
                TaskStatus::Done,
                true,
            )
            .unwrap();
        let proposals = Intents::new().resolve("neue tabelle");
        let scene = DesktopScene::new(
            &workspace,
            IntentOverlay::new(proposals, "neue tabelle", SearchVisibility::Open, 0),
            Chrome::basic(
                NavFocus::Typing,
                StatusTelemetry::new("10:30", "UEFI PE32+", false, 100),
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let compositor = DesktopCompositor::new();

        let mut ref_pixels = vec![0u32; 320 * 200];
        let mut ref_fb = SliceFramebuffer::new(&mut ref_pixels, 320, 200).unwrap();
        compositor.render(&scene, &mut ref_fb);
        let expected_hash = GopSnapshotHash::of_framebuffer(&ref_fb);

        let sentinel = 0xDEAD_BEEFu32;
        let mut gop_pixels = vec![sentinel; 352 * 200];
        let mut raw_gop = GopFramebuffer::new(fb_info, &mut gop_pixels).unwrap();
        {
            let mut clipped = ClippedGopFramebuffer::new(
                &mut raw_gop as &mut dyn badger_compositor::Framebuffer,
                Rect::new(0, 0, 320, 200),
            );
            let mut counted =
                CountedGopFramebuffer::new(&mut clipped as &mut dyn badger_compositor::Framebuffer);
            compositor.render(&scene, &mut counted);
        }
        assert_eq!(raw_gop.snapshot_hash(), expected_hash);
        for y in 0..200usize {
            for pad_x in 320..352usize {
                assert_eq!(raw_gop.pixels()[y * 352 + pad_x], sentinel);
            }
        }
    }

    #[test]
    fn linux_sim_i18n_live_language_switch_end_to_end() {
        use badger_abi::{CapSlot, FrozenPage, LanguageTag, TaskStatus};
        use badger_compositor::{
            Chrome, DesktopCompositor, DesktopScene, DesktopStrings, IntentOverlay, NavFocus,
            PixelChecksum, SearchVisibility, ShortcutPopupState, SliceFramebuffer, StatusTelemetry,
            ThemeMode,
        };
        use badger_intent::{
            AppCommandLookup, IntentKind, IntentLookup, Intents, ResolvedAction,
            StickyIntentLookup, SystemLanguagePack,
        };
        use badger_privacy::{
            SecureAttentionKey, SettingKey, SettingValue, SettingsCatalog, SettingsVault,
        };
        use badger_storage::AppId;
        use badger_text::{
            DocumentKind, EditorCommands, EditorSession, NullDiagnostics, ProseLens, TextBuffer,
        };
        use badger_virtio_input::{
            evdev, EvdevInputSource, FakeRawEventSource, InputSource, LocalizedInput,
            LocalizedKeymap, PointerBounds, RawInputEvent, RingInputLog,
        };
        use badger_workspace::{TaskKind, Workspace};

        let mut sak = SecureAttentionKey::new(0x1188);
        let mut settings: SettingsVault =
            SettingsVault::new(0x1188, FrozenPage::new(CapSlot::new(9)));
        let app = AppId::new(1).unwrap();

        let mut engine = StickyIntentLookup::new(Intents::new());
        let mut editor = EditorSession::open(
            TextBuffer::<128>::parse("Hello world").unwrap(),
            DocumentKind::Prose,
            ProseLens::new(),
            NullDiagnostics::new(),
        );
        let cmds = EditorCommands::new(DocumentKind::Prose);

        let mut raw = FakeRawEventSource::<12>::new();
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_APOSTROPHE)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Q)));
        assert!(raw.push(RawInputEvent::key_release(evdev::KEY_RIGHTALT)));
        assert!(raw.push(RawInputEvent::key_press(evdev::KEY_Y)));
        let evdev = EvdevInputSource::with_keymap(
            raw,
            LocalizedKeymap::for_language(settings.snapshot().locale()),
            PointerBounds::new(640, 480),
        );
        let mut input =
            badger_virtio_input::ObservedInputSource::new(evdev, RingInputLog::<8>::new());

        let mut ws = Workspace::new();
        ws.open_task(TaskKind::Note, "Draft", "Body", TaskStatus::Idle, true)
            .unwrap();
        let compositor = DesktopCompositor::new();
        let render_checksum = |lang: LanguageTag, proposals, sheet| {
            let strings = DesktopStrings::for_language(lang);
            let scene = DesktopScene::new(
                &ws,
                IntentOverlay::new(proposals, "", SearchVisibility::Open, 0),
                Chrome::basic(
                    NavFocus::Typing,
                    StatusTelemetry::new("10:00", "SAT 19 DEC", true, 95),
                )
                .with_shortcut_popup(ShortcutPopupState::open(sheet))
                .with_strings(strings),
                badger_compositor::DesktopTheme::for_mode(ThemeMode::Light),
                None,
            );
            let mut pixels = vec![0u32; 640 * 360];
            let mut fb = SliceFramebuffer::new(&mut pixels, 640, 360).unwrap();
            compositor.render(&scene, &mut fb);
            PixelChecksum::new(&pixels).value()
        };

        // 1. Initial EN state
        assert_eq!(settings.snapshot().locale(), LanguageTag::EN_US);
        assert_eq!(
            engine.resolve("brief history").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::WebSearch)
        );
        assert_eq!(editor.shortcut_sheet().title(), "TEXT · WRITE");
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('y')
        );
        let en_hash = render_checksum(
            settings.snapshot().locale(),
            engine.resolve(""),
            editor.shortcut_sheet(),
        );

        // 2. Trusted-Path live switch EN -> DE (via de-DE regional tag)
        let pid_de = settings
            .propose(
                app,
                SettingKey::Locale,
                SettingValue::Locale(LanguageTag::DE_DE),
            )
            .unwrap();
        let snap_de = settings.confirm(sak.press(), pid_de).unwrap();
        let de_lang = snap_de.locale();
        engine.inner_mut().set_language(de_lang);
        engine.invalidate();
        editor.set_language(de_lang);
        input.set_language(de_lang);

        let de_pack = SystemLanguagePack::for_language(de_lang);
        assert_eq!(
            engine.resolve("neue tabelle").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::SpreadsheetCreate)
        );
        let de_cmd_lookup = AppCommandLookup::for_language(&engine, 1, cmds.specs(), de_pack);
        assert_eq!(
            de_cmd_lookup
                .resolve("rückgängig")
                .top()
                .unwrap()
                .label_for(&de_pack)
                .as_str(),
            "Rückgängig"
        );
        // False-friend regression: "bald" in DE must NOT trigger Bold.
        assert_eq!(
            de_cmd_lookup.resolve("bald").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::WebSearch)
        );
        assert_eq!(editor.shortcut_sheet().title(), "TEXT · SCHREIBEN");
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('z')
        );
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('ä')
        );
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('@')
        );
        let de_hash = render_checksum(de_lang, engine.resolve(""), editor.shortcut_sheet());
        assert_ne!(
            en_hash, de_hash,
            "EN and DE rendered desktop frames must differ"
        );

        // 3. Trusted-Path live switch DE -> EN
        let pid_en = settings
            .propose(
                app,
                SettingKey::Locale,
                SettingValue::Locale(LanguageTag::EN_US),
            )
            .unwrap();
        let snap_en = settings.confirm(sak.press(), pid_en).unwrap();
        let en_lang = snap_en.locale();
        engine.inner_mut().set_language(en_lang);
        engine.invalidate();
        editor.set_language(en_lang);
        input.set_language(en_lang);

        assert_eq!(
            engine.resolve("brief history").top().unwrap().action(),
            ResolvedAction::BuiltIn(IntentKind::WebSearch)
        );
        assert_eq!(editor.shortcut_sheet().title(), "TEXT · WRITE");
        assert_eq!(
            input
                .poll_event()
                .unwrap()
                .unwrap()
                .as_key()
                .unwrap()
                .text(),
            Some('y')
        );
        let restored_en_hash =
            render_checksum(en_lang, engine.resolve(""), editor.shortcut_sheet());
        assert_eq!(
            en_hash, restored_en_hash,
            "EN -> DE -> EN round-trip must restore identical pixel snapshot"
        );
    }

    #[test]
    fn x86_64_consumer_hardware_without_pcid_iommu_or_com1_boots_microkernel_on_1024x600() {
        use badger_abi::TaskStatus;
        use badger_compositor::{
            Chrome, DesktopCompositor, DesktopScene, DesktopTheme, Framebuffer, IntentOverlay,
            NavFocus, StatusTelemetry, ThemeMode,
        };
        use badger_core::{
            AbsentIommu, AsidCompensatedPlatform, CounterFrequency, DriverAdmissionPolicy,
            FakeConsole, HardwareSubstrate, Iommu, IrqChip, Kernel, LoggedKernel, Microkernel,
            MirroredConsole, Mmu, Platform, Timer, TlbDiscipline,
        };
        use badger_intent::ProposalList;
        use badger_workspace::{TaskKind, Workspace};
        use badger_x86_64::{
            AcpiBoardTopology, ApicIrqChip, ApicTimer, AuditedX86Platform, BoundedMmio,
            BoundedPortBus, CountedIrqChip, FakeCpuid, FakeMmioBus, FakePortBus, FakeTsc,
            FakeX86CpuControl, FramebufferConsole, GopFramebuffer, IoApicDescriptor,
            IommuEnforcedPlatform, LegacyPicSilencer, MonotonicTsc, PcidMode, PortBus,
            RingTrapQueue, SafeApicIrqChip, SafeX86Mmu, UefiFramebuffer, X86ContextBank, X86Mmu,
            X86PageTable, X86_64Cpu, X86_64Platform, APIC_MMIO_SPAN, IOAPIC_DEFAULT_PHYS,
            LAPIC_DEFAULT_PHYS, PIC1_DATA_PORT, PIC2_DATA_PORT, PIC_MASK_ALL,
        };

        // 1. Model Asus Eee PC 1015PX (Atom N570: no PCID, no DMAR/IVRS IOMMU, 4 logical CPUs,
        //    IOAPIC @ 0xFEC00000, 1024x600 linear framebuffer, no COM1).
        let topology = AcpiBoardTopology::<4, 4, 4>::new(LAPIC_DEFAULT_PHYS)
            .with_processor()
            .with_processor()
            .with_processor()
            .with_processor()
            .with_io_apic(IoApicDescriptor::new(0, IOAPIC_DEFAULT_PHYS, 0))
            .unwrap();
        let cpuid = FakeCpuid::without_pcid();
        let cpu = X86_64Cpu::from_hardware_probe(FakeX86CpuControl::new(), &cpuid, &topology);
        assert_eq!(cpu.pcid_mode(), PcidMode::Disabled);
        assert_eq!(
            cpu.capabilities().tlb_discipline(),
            TlbDiscipline::FlushOnDomainSwitch
        );
        assert_eq!(
            cpu.capabilities().bus_master_policy(),
            DriverAdmissionPolicy::RequireVerifiedSafeRust
        );

        // 2. One-shot legacy 8259A PIC masking before APIC bring-up.
        let mut pic1_ports = FakePortBus::<4>::new();
        let mut pic2_ports = FakePortBus::<4>::new();
        {
            let mut silencer = LegacyPicSilencer::new(
                BoundedPortBus::new(&mut pic1_ports, PIC1_DATA_PORT, 1),
                BoundedPortBus::new(&mut pic2_ports, PIC2_DATA_PORT, 1),
            );
            silencer.mask_all().unwrap();
        }
        assert_eq!(pic1_ports.read_u8(PIC1_DATA_PORT).unwrap(), PIC_MASK_ALL);
        assert_eq!(pic2_ports.read_u8(PIC2_DATA_PORT).unwrap(), PIC_MASK_ALL);

        // 3. Boot unmodified Microkernel with AbsentIommu + PCID-disabled X86Mmu, mirroring
        //    boot diagnostics directly onto the 1024x600 FramebufferConsole.
        let fb_info = UefiFramebuffer::new(0xE000_0000, 1024, 600, 1024);
        let mut pixels = vec![0u32; 1024 * 600];

        let mut log = FakeConsole::<1024>::new();
        let lines_painted = {
            let mut gop = GopFramebuffer::new(fb_info, &mut pixels).unwrap();
            let mut screen = FramebufferConsole::new(&mut gop as &mut dyn Framebuffer);
            screen.clear();

            let mut pool = [X86PageTable::empty(); 16];
            let mut mmu = SafeX86Mmu::new(X86Mmu::<badger_x86_64::FakeTlbFence, 8>::with_pcid(
                badger_x86_64::FakeTlbFence::new(),
                0x0010_0000,
                cpu.pcid_mode(),
                &mut pool,
            ));
            let lapic = BoundedMmio::new(FakeMmioBus::<256>::new(), APIC_MMIO_SPAN);
            let ioapic = BoundedMmio::new(FakeMmioBus::<64>::new(), 256);
            let mut safe_irq = SafeApicIrqChip::new(ApicIrqChip::new(lapic, ioapic));
            let mut irq_chip = CountedIrqChip::new(&mut safe_irq as &mut dyn IrqChip);
            let freq = CounterFrequency::new(1_000_000).unwrap();
            let mut timer = ApicTimer::new(
                BoundedMmio::new(FakeMmioBus::<256>::new(), APIC_MMIO_SPAN),
                MonotonicTsc::new(FakeTsc::new(0), 0),
                freq,
                0,
            );
            let substrate = HardwareSubstrate::with_contexts(
                &mut mmu as &mut dyn Mmu,
                &mut irq_chip as &mut dyn IrqChip,
                &mut timer as &mut dyn Timer,
                X86ContextBank::<16>::new(),
            );
            let mut absent = AbsentIommu::new();
            let mut raw = X86_64Platform::new(
                cpu,
                RingTrapQueue::<16>::new(),
                substrate,
                &mut absent as &mut dyn Iommu,
            );
            let mut iommu_guard = IommuEnforcedPlatform::new(&mut raw as &mut dyn Platform);
            let mut audited = AuditedX86Platform::new(&mut iommu_guard as &mut dyn Platform);
            let platform = AsidCompensatedPlatform::new(&mut audited as &mut dyn Platform);

            let mut mirrored = MirroredConsole::new(&mut log, &mut screen);
            let _live = LoggedKernel::new(Microkernel::new(platform)).boot(&mut mirrored);
            screen.lines_written()
        };

        let boot_text = log.text().unwrap();
        assert!(boot_text.contains("[x86_64] IOMMU: absent"));
        assert!(boot_text.contains("ASID: absent (software flush)"));
        assert!(boot_text.contains("DMA policy: forbid(unsafe_code)"));
        assert!(boot_text.contains("[OK  ] Kernel up and running"));
        assert!(lines_painted >= 4);

        // 4. Render the 1024x600 Intent-First Desktop frame cleanly onto the same framebuffer.
        let mut ws = Workspace::new();
        ws.open_task(
            TaskKind::Note,
            "Welcome to Badger OS",
            "Offline",
            TaskStatus::Idle,
            true,
        )
        .unwrap();
        let scene = DesktopScene::new(
            &ws,
            IntentOverlay::closed(ProposalList::empty()),
            Chrome::basic(
                NavFocus::Typing,
                StatusTelemetry::new("12:00", "1015PX", false, 100),
            ),
            DesktopTheme::for_mode(ThemeMode::Light),
            None,
        );
        let mut gop = GopFramebuffer::new(fb_info, &mut pixels).unwrap();
        let before = gop.snapshot_hash();
        let _ = DesktopCompositor::new().render(&scene, &mut gop);
        let after = gop.snapshot_hash();
        assert_ne!(before, after);
    }

    #[test]
    fn x86_64_ring3_elf64_ipc_move_freeze_and_page_fault_isolation() {
        use badger_core::{
            AccessAttempt, CapTransfer, Capability, ChannelCap, ChannelRights, CoreReaction,
            ElfFault, ElfImage, ElfMachine, EndpointId, FakeProcessSpace, FaultKind, IpcReaction,
            IpcVerb, PageFaultRecord, PageMapping, ProcessCapOp, ProcessCapOutcome,
            ProcessMemoryOutcome, Reaction, RendezvousEndpointBank, SafeEndpointBank,
            SyscallPayload,
        };
        use badger_x86_64::{
            ring3_selectors_match_star, CanonicalContextBank, GdtTable, PcidMode, SyscallMsrConfig,
            TaskStateSegment, X86ContextBank, X86Mmu, X86PageTable, X86SyscallAbi, X86TrapFrame,
            X86TrapVector, EFER_NXE, EFER_SCE, PTE_NO_EXECUTE, PTE_USER, PTE_WRITABLE,
        };

        fn build_x86_64_elf(text_flags: u32) -> Vec<u8> {
            let mut img = vec![0u8; 0x3000];
            // ELF64 little-endian ET_EXEC EM_X86_64 (62) header
            img[0..4].copy_from_slice(b"\x7fELF");
            img[4] = 2; // ELFCLASS64
            img[5] = 1; // ELFDATA2LSB
            img[6] = 1; // EV_CURRENT
            img[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
            img[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
            img[20..24].copy_from_slice(&1u32.to_le_bytes());
            img[24..32].copy_from_slice(&0x0040_0000u64.to_le_bytes()); // e_entry
            img[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff
            img[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
            img[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
            img[56..58].copy_from_slice(&3u16.to_le_bytes()); // e_phnum

            let write_phdr = |buf: &mut [u8], idx: usize, flags: u32, off: u64, va: u64| {
                let p = 64 + idx * 56;
                buf[p..p + 4].copy_from_slice(&1u32.to_le_bytes()); // PT_LOAD
                buf[p + 4..p + 8].copy_from_slice(&flags.to_le_bytes());
                buf[p + 8..p + 16].copy_from_slice(&off.to_le_bytes());
                buf[p + 16..p + 24].copy_from_slice(&va.to_le_bytes());
                buf[p + 24..p + 32].copy_from_slice(&va.to_le_bytes());
                buf[p + 32..p + 40].copy_from_slice(&0x100u64.to_le_bytes());
                buf[p + 40..p + 48].copy_from_slice(&0x100u64.to_le_bytes());
                buf[p + 48..p + 56].copy_from_slice(&0x1000u64.to_le_bytes());
            };
            write_phdr(&mut img, 0, text_flags, 0x1000, 0x0040_0000); // .text
            write_phdr(&mut img, 1, 4, 0x2000, 0x0040_1000); // .rodata (R--)
            write_phdr(&mut img, 2, 6, 0x2100, 0x0040_2000); // .data   (RW-)
            img
        }

        // 1. Verify W^X rejection on W+X ELF64 and clean acceptance of strict x86_64 ELF64.
        let wx_bad = build_x86_64_elf(7); // PF_R | PF_W | PF_X
        assert_eq!(
            ElfImage::parse(&wx_bad, ElfMachine::X86_64).err(),
            Some(ElfFault::WriteExecuteViolation)
        );
        let valid_elf = build_x86_64_elf(5); // PF_R | PF_X
        let parsed = ElfImage::parse(&valid_elf, ElfMachine::X86_64).unwrap();
        assert_eq!(parsed.entry_point(), 0x0040_0000);
        assert_eq!(parsed.total_pages(), 3);

        // 2. Verify GDT + TSS.RSP0 + syscall/sysret MSR invariants match X86TrapFrame selectors.
        let tss = TaskStateSegment::new(0xFFFF_FFFF_8020_0000);
        let gdt = GdtTable::for_tss_address(0xFFFF_FFFF_8010_0000);
        let msrs = SyscallMsrConfig::new(0xFFFF_FFFF_8000_4000).unwrap();
        assert_eq!(tss.iomap_base(), 104);
        assert_eq!(gdt.tss_base(), 0xFFFF_FFFF_8010_0000);
        assert!(ring3_selectors_match_star(msrs));
        assert_eq!(msrs.efer_bits(), EFER_SCE | EFER_NXE);

        // 3. Map ELF64 segments into real 4-level X86Mmu (PCID disabled, Atom N570) and verify
        //    strict hardware W^X (NX on .rodata/.data, RO on .text/.rodata, User bit on all).
        let mut pool = [X86PageTable::empty(); 16];
        let mut mmu = X86Mmu::<badger_x86_64::FakeTlbFence, 8>::with_pcid(
            badger_x86_64::FakeTlbFence::new(),
            0x0010_0000,
            PcidMode::Disabled,
            &mut pool,
        );
        let dom1 = DomainId::new(1);
        let dom2 = DomainId::new(2);
        let mut next_frame = 0x2000_0000u64;
        for dom in [dom1, dom2] {
            for seg in parsed.segments() {
                for page in seg.pages() {
                    let frame = FrameAddress::from_aligned(next_frame).unwrap();
                    next_frame += 4096;
                    mmu.map(PageMapping::new(dom, page.vpage(), frame, seg.access()))
                        .unwrap();
                }
            }
        }
        let text_pte = mmu
            .lookup(dom1, VirtualPage::from_aligned(0x0040_0000).unwrap())
            .unwrap();
        let ro_pte = mmu
            .lookup(dom1, VirtualPage::from_aligned(0x0040_1000).unwrap())
            .unwrap();
        let rw_pte = mmu
            .lookup(dom1, VirtualPage::from_aligned(0x0040_2000).unwrap())
            .unwrap();
        assert_ne!(text_pte.raw() & PTE_USER, 0);
        assert_eq!(text_pte.raw() & PTE_WRITABLE, 0);
        assert_eq!(text_pte.raw() & PTE_NO_EXECUTE, 0);
        assert_eq!(ro_pte.raw() & PTE_WRITABLE, 0);
        assert_ne!(ro_pte.raw() & PTE_NO_EXECUTE, 0);
        assert_ne!(rw_pte.raw() & PTE_WRITABLE, 0);
        assert_ne!(rw_pte.raw() & PTE_NO_EXECUTE, 0);

        // 4. Boot two isolated Ring-3 domains over LinuxSimPlatform + badger-core IpcReaction
        //    and drive 8-register X86SyscallAbi RPC + zero-copy Move + zero-copy Freeze.
        let mut sim = LinuxSimPlatform::new();
        let mut contexts = CanonicalContextBank::new(X86ContextBank::<16>::new());
        let ten_ms = TimerQuantum::from_millis(10).unwrap();
        let fifty_ms = TimerQuantum::from_millis(50).unwrap();
        let quota = ProcessQuota::new(
            ten_ms,
            CpuQuota::unbounded(fifty_ms),
            RamQuota::from_pages(8).unwrap(),
        )
        .unwrap();
        let span = FrameSpan::new(FrameAddress::from_aligned(0x7100_0000).unwrap(), 16);
        let processes = SafeProcessSpace::new(16, 4, FakeProcessSpace::<4, 8, 16>::new(span));
        let endpoints = SafeEndpointBank::new(8, 4, RendezvousEndpointBank::<4, 4>::new());
        let mut ipc = IpcReaction::new(processes, endpoints, CoreReaction::new());
        let ep = EndpointId::new(1);
        let epoch = ipc.open_endpoint(ep).unwrap();

        for (dom, arg) in [(dom1, 1u64), (dom2, 2u64)] {
            let boot = TaskBootstrap::new(dom, parsed.entry_point(), 0x0080_0000, arg).unwrap();
            contexts.spawn(boot).unwrap();
            ipc.spawn(
                ProcessBlueprint::new(
                    SandboxProfile::APPLICATION,
                    8,
                    ProcessSpec::new(boot, quota),
                ),
                &mut sim,
            )
            .unwrap();
        }
        let ProcessCapOutcome::Granted(ch1) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom1,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted ch1");
        };
        let ProcessCapOutcome::Granted(ch2) = ipc
            .apply_capability(
                ProcessCapOp::Grant {
                    domain: dom2,
                    cap: Capability::Channel(ChannelCap::with_epoch(
                        ep,
                        ChannelRights::Bidirectional,
                        epoch,
                    )),
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Granted ch2");
        };

        let move_va = VirtualPage::from_aligned(0x0090_0000).unwrap();
        let freeze_va = VirtualPage::from_aligned(0x0090_1000).unwrap();
        let ProcessMemoryOutcome::Allocated(move_page) = ipc
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: move_va,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated move_page");
        };
        let ProcessMemoryOutcome::Allocated(freeze_page) = ipc
            .apply_memory(
                dom1,
                ProcessMemoryOp::AllocateAndMap {
                    vpage: freeze_va,
                    access: PageAccess::ReadWrite,
                },
                &mut sim,
            )
            .unwrap()
        else {
            panic!("expected Allocated freeze_page");
        };

        // Round-trip 6-word + 2-meta IPC through X86TrapFrame / X86SyscallAbi (zero memory copy).
        let mut call_frame = *contexts.inner().frame(dom1).unwrap();
        X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
            IpcVerb::Call,
            ch1,
            [0x100, 11, 22, 33, 44, 55],
            CapTransfer::Move(move_page.slot()),
        ))
        .write_into(&mut call_frame);
        let call_event = X86TrapVector::Syscall.to_kernel_event(&call_frame);

        let mut recv_frame = *contexts.inner().frame(dom2).unwrap();
        X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
            IpcVerb::Receive,
            ch2,
            [0; 6],
            CapTransfer::None,
        ))
        .write_into(&mut recv_frame);
        let recv_event = X86TrapVector::Syscall.to_kernel_event(&recv_frame);

        sim.enqueue_domain_trap(dom1, call_event);
        sim.enqueue_domain_trap(dom2, recv_event);

        // dom1 Calls + Moves `move_page` -> blocks and switches to dom2; dom2 Receives.
        let ev1 = sim.next_event();
        ipc.react(ev1, &mut sim);
        assert_eq!(sim.active_domain(), dom2);
        let ev2 = sim.next_event();
        ipc.react(ev2, &mut sim);
        assert!(
            sim.mapping_at(dom1, move_va).is_none(),
            "zero-copy Move unmapped sender's Exclusive page"
        );

        // dom2 Replies back so dom1 resumes cleanly, then dom1 sends Freeze(freeze_page).
        let mut reply_frame = X86TrapFrame::user_initial(0x40_0020, 0x80_0000);
        X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
            IpcVerb::Reply,
            ch2,
            [0x101, 165, 39, 5, 0, 0],
            CapTransfer::None,
        ))
        .write_into(&mut reply_frame);
        sim.enqueue_domain_trap(dom2, X86TrapVector::Syscall.to_kernel_event(&reply_frame));
        let ev3 = sim.next_event();
        ipc.react(ev3, &mut sim);

        let mut freeze_frame = X86TrapFrame::user_initial(0x40_0040, 0x80_0000);
        X86SyscallAbi::from_payload(SyscallPayload::ipc_request(
            IpcVerb::Send,
            ch1,
            [0x200, 4096, 0, 0, 0, 0],
            CapTransfer::Freeze(freeze_page.slot()),
        ))
        .write_into(&mut freeze_frame);
        sim.enqueue_domain_trap(dom1, X86TrapVector::Syscall.to_kernel_event(&freeze_frame));
        sim.enqueue_domain_trap(dom2, recv_event);
        let ev4 = sim.next_event();
        ipc.react(ev4, &mut sim);
        let ev5 = sim.next_event();
        ipc.react(ev5, &mut sim);
        assert_eq!(
            sim.mapping_at(dom1, freeze_va).map(|(_, acc)| acc),
            Some(PageAccess::ReadOnly),
            "zero-copy Freeze downgraded sender's page to immutable ReadOnly"
        );

        // 5. Verify hardware #PF decoding for both W^X NX fetch and Frozen write violations,
        //    and prove Fault isolation terminates ONLY dom1 while healthy dom2 survives.
        let nx_pf = X86TrapVector::decode(14, (1 << 4) | (1 << 2) | 1, 0x0040_2000)
            .to_kernel_event(&call_frame);
        assert_eq!(
            nx_pf,
            KernelEvent::PageFault(PageFaultRecord::new(
                0x0040_2000,
                AccessAttempt::InstructionFetch,
                FaultKind::PermissionDenied,
            ))
        );

        let frozen_write_pf = X86TrapVector::decode(14, (1 << 2) | (1 << 1) | 1, freeze_va.raw())
            .to_kernel_event(&call_frame);
        assert_eq!(
            frozen_write_pf,
            KernelEvent::PageFault(PageFaultRecord::new(
                freeze_va.raw(),
                AccessAttempt::Write,
                FaultKind::PermissionDenied,
            ))
        );

        // Deliver dom1's Frozen-page write #PF to badger-core -> dom1 is terminated & cleaned up,
        // while dom2 remains active and healthy!
        ipc.apply_memory(
            dom2,
            ProcessMemoryOp::AllocateAndMap {
                vpage: VirtualPage::from_aligned(0x0091_0000).unwrap(),
                access: PageAccess::ReadWrite,
            },
            &mut sim,
        )
        .unwrap();
        sim.enqueue_domain_trap(dom1, frozen_write_pf);
        // Ensure dom1 is active when its #PF fires
        sim.apply(KernelIntent::ActivateDomain(dom1)).unwrap();
        let fault_ev = sim.next_event();
        ipc.react(fault_ev, &mut sim);

        assert!(
            sim.mapping_at(dom1, freeze_va).is_none(),
            "faulting Ring-3 domain dom1 had all mappings purged on #PF isolation"
        );
        assert!(
            sim.mapping_at(dom2, VirtualPage::from_aligned(0x0091_0000).unwrap())
                .is_some(),
            "healthy peer domain dom2 remained completely isolated and unaffected"
        );
        assert_eq!(sim.active_domain(), dom2);
    }

    #[test]
    fn eeepc_1015px_mcfg_ahci_badger_store_encrypted_realm_power_loss_and_dma_quarantine() {
        use badger_abi::{CapSlot, DmaHandle, ExclusivePage};
        use badger_ahci::{
            AhciFault, AhciPort, AhciPortDmaLayout, FakeAhciDescriptors, FakeAhciMmio,
            PartitionedBlockDevice, PX_CMD_FRE, PX_CMD_ST,
        };
        use badger_dma::{DeviceResetProof, DmaAddress, DmaBuf, DmaPage, FakeDma, SafeDma};
        use badger_storage::{
            AppId, ChaCha20Poly1305, ContainerArchive, QuotaLimit, RealmId, RealmKey, RealmStorage,
            ScopedPath, Storage,
        };
        use badger_store::{
            BlockDevice, BlockId, CrashInjectedDevice, CrashPolicy, DeviceFault, FakeRamDisk,
            LogStore, ObjectStore, BLOCK_SIZE,
        };
        use badger_x86_64::{
            FakePciConfigSpace, McfgSegment, PciBdf, PciEcamScanner, PCI_CLASS_MASS_STORAGE,
            PCI_CMD_BUS_MASTER, PCI_CMD_MEMORY_SPACE, PCI_DEVICE_ICH7M_AHCI, PCI_PROGIF_AHCI,
            PCI_SUBCLASS_SATA, PCI_VENDOR_INTEL,
        };

        // 1. PCIe ECAM scan (from ACPI MCFG) finds Asus Eee PC 1015PX ICH7-M AHCI at 00:1f.2 (8086:27c1)
        let mcfg = McfgSegment::new(0xE000_0000, 0, 0, 63);
        let mut pci = FakePciConfigSpace::<8>::new();
        assert!(pci.insert_device(
            PciBdf::new(0, 0x1f, 0).unwrap(),
            PCI_VENDOR_INTEL,
            0x27BC,
            0x06,
            0x01,
            0x00,
            0x02,
            true,
            0,
        ));
        assert!(pci.insert_device(
            PciBdf::new(0, 0x1f, 2).unwrap(),
            PCI_VENDOR_INTEL,
            PCI_DEVICE_ICH7M_AHCI,
            PCI_CLASS_MASS_STORAGE,
            PCI_SUBCLASS_SATA,
            PCI_PROGIF_AHCI,
            0x02,
            false,
            0xF7EB_C000,
        ));
        let mut scanner = PciEcamScanner::new(pci, mcfg.start_bus(), mcfg.start_bus());
        let ahci_dev = scanner.find_ahci_controller().unwrap().unwrap();
        assert!(ahci_dev.is_ich7m_ahci());
        assert_eq!(ahci_dev.bar5_phys(), 0xF7EB_C000);
        let cmd = scanner.enable_bus_master_mmio(ahci_dev.bdf()).unwrap();
        assert_ne!(cmd & (PCI_CMD_MEMORY_SPACE | PCI_CMD_BUS_MASTER), 0);

        // 2. Initialize pure forbid(unsafe_code) AHCI 1.1 driver over badger-dma and verify R3 quarantine
        let layout = AhciPortDmaLayout::new(
            DmaAddress::new(0x0010_0000),
            DmaAddress::new(0x0010_0400),
            DmaAddress::new(0x0010_0800),
        )
        .unwrap();
        let buf = DmaBuf::new(
            DmaPage::zeroed(),
            ExclusivePage::new(CapSlot::new(1)),
            DmaAddress::new(0x0020_0000),
        );
        let dma_handle = DmaHandle::new(CapSlot::new(2));
        let mut ahci_mmio = FakeAhciMmio::with_active_sata_port(0);
        ahci_mmio.inject_command_hang(true);
        let mut ahci_port = AhciPort::probe_and_init(
            ahci_mmio,
            FakeAhciDescriptors::new(),
            SafeDma::new(FakeDma::<16>::new()),
            dma_handle,
            layout,
            buf,
            256,
        )
        .unwrap()
        .with_poll_budget(4);

        assert_eq!(
            ahci_port.write_block(BlockId::new(1), &[0x77u8; BLOCK_SIZE]),
            Err(DeviceFault::Timeout)
        );
        assert!(ahci_port.is_quarantined());
        assert_eq!(ahci_port.mmio().px_cmd() & (PX_CMD_ST | PX_CMD_FRE), 0);
        let wrong_proof = DeviceResetProof::new(DmaHandle::new(CapSlot::new(99)), 1);
        assert_eq!(
            ahci_port.recover_after_reset(&wrong_proof),
            Err(AhciFault::Quarantined)
        );

        // 3. Confine badger-store strictly to a dedicated partition slice (start LBA 8, 64 blocks)
        //    so host Linux sectors 0..8 remain untouched, then verify CoW Merkle + A/B Superblock +
        //    ChaCha20-Poly1305 encrypted User-Realm + sudden power-loss recovery without fsck.
        let mut physical_disk = FakeRamDisk::<72>::new();
        let host_linux_mbr = [0xAAu8; BLOCK_SIZE];
        physical_disk
            .write_block(BlockId::new(0), &host_linux_mbr)
            .unwrap();

        let user_realm = RealmId::new(1).unwrap();
        let notes_app = AppId::new(10).unwrap();
        let key =
            RealmKey::derive_from_passphrase(b"eeepc-1015px-secret", b"badger-salt", 8).unwrap();
        let note_path = ScopedPath::parse("eeepc_note.txt").unwrap();

        let (mut recovered_part, committed_root) = {
            let partition = PartitionedBlockDevice::new(physical_disk, 8, 64).unwrap();
            let crash_dev = CrashInjectedDevice::<_, 16>::new(partition, CrashPolicy::Healthy);
            let store = LogStore::<_, 64, 16, 8, 4>::format(crash_dev, 8).unwrap();
            let (mut storage, owner) = RealmStorage::<_, _, 2, 4, 4, 4, 256, 512>::bootstrap(
                store,
                ChaCha20Poly1305::new(),
                0x1015_BEEF_0000_0001,
            );
            storage
                .create_realm(&owner, user_realm, QuotaLimit::new(256, 8))
                .unwrap();
            let realm_cap = storage.unlock_realm(user_realm, key).unwrap();

            let mut bundle = ContainerArchive::<4, 256>::new();
            bundle
                .put(ScopedPath::parse("manifest").unwrap(), b"app=notes")
                .unwrap();
            let installed = storage
                .install_package(&realm_cap, notes_app, 1, &bundle, QuotaLimit::new(128, 4))
                .unwrap();

            storage
                .write_data_entry(&installed.data_cap(), &note_path, b"Badger OS 1015PX ok!")
                .unwrap();
            let root = storage
                .store()
                .resolve_root(badger_storage::root_id_for(
                    user_realm,
                    notes_app,
                    badger_storage::ContainerSpace::Data,
                ))
                .expect("committed encrypted data root");

            // Inject sudden power loss during a second write -> uncommitted write fails, disk stays consistent!
            storage
                .store_mut()
                .device_mut()
                .arm(CrashPolicy::FailOnFlush { flush_number: 1 });
            assert!(storage
                .write_data_entry(&installed.data_cap(), &note_path, b"partial-uncommitted")
                .is_err());

            (storage.into_store().into_device().into_durable(), root)
        };

        // Verify PartitionedBlockDevice protected host LBA 0 from all Badger OS writes.
        let mut check_mbr = [0u8; BLOCK_SIZE];
        recovered_part
            .inner_mut()
            .read_block(BlockId::new(0), &mut check_mbr)
            .unwrap();
        assert_eq!(
            check_mbr, host_linux_mbr,
            "PartitionedBlockDevice protected host LBA 0 from all Badger OS writes"
        );

        // Cold-boot remount from the raw physical disk partition with zero fsck:
        let mut remounted_store = LogStore::<_, 64, 16, 8, 4>::mount(recovered_part).unwrap();
        assert_eq!(
            remounted_store.resolve_root(badger_storage::root_id_for(
                user_realm,
                notes_app,
                badger_storage::ContainerSpace::Data,
            )),
            Some(committed_root),
            "CoW Merkle A/B superblock recovered exact committed encrypted realm root without fsck"
        );
        // Verify the ciphertext blob on disk is non-empty and encrypted (ChaCha20-Poly1305 AEAD).
        let mut ciphertext = [0u8; 512];
        let ct_len = remounted_store
            .read_object(committed_root, &mut ciphertext)
            .unwrap();
        assert!(ct_len > 0);
        // Plaintext note must NOT appear in cleartext on disk (ChaCha20-Poly1305 AEAD enforced).
        assert!(!ciphertext[..ct_len]
            .windows(b"Badger OS 1015PX ok!".len())
            .any(|w| w == b"Badger OS 1015PX ok!"));
    }

    #[test]
    fn eeepc_1015px_ps2_alt_space_intent_typing_over_shared_badger_desktop() {
        use core::cell::RefCell;

        use badger_compositor::{NavFocus, SearchVisibility, ThemeMode};
        use badger_core::FakeMachinePower;
        use badger_desktop::{
            DesktopAccount, DesktopHostSlot, DesktopStorageSlots, GatedDesktop, MountedDesktop,
            ProvisionedAuthority, ScreenSize,
        };
        use badger_ps2::Ps2Keyboard;
        use badger_storage::ObjectStore;
        use badger_store::{BlockDevice as StoreBlockDevice, FakeRamDisk, LogStore};

        let mut disk = FakeRamDisk::<64>::new();
        let dyn_disk: &mut dyn StoreBlockDevice = &mut disk;
        let store = RefCell::new(
            LogStore::<&mut dyn StoreBlockDevice, 64, 32, 4, 8>::format(dyn_disk, 6).unwrap(),
        );
        let dyn_store: &RefCell<dyn ObjectStore + '_> = &store;
        let mut storage = DesktopStorageSlots::new();
        let mut host_slot = DesktopHostSlot::new();
        let mounted = MountedDesktop::mount(dyn_store, &mut storage, &mut host_slot).unwrap();

        let mut gated = GatedDesktop::bootstrap_welcome(
            mounted,
            FakeMachinePower::new(),
            ProvisionedAuthority::new(0x1015_00FF).into_authority(),
            DesktopAccount::mario(),
            b"password",
            "Welcome to Badger OS",
            "Asus Eee PC 1015PX",
            "Hello",
        );

        let screen = ScreenSize::new(1024, 600);
        let mut ps2 = Ps2Keyboard::new();

        // Feed real AT Set-1 scancodes: Left Alt down (0x38), Space down (0x39), Space up (0xB9),
        // Left Alt up (0xB8), then 'h' down (0x23), 'h' up (0xA3).
        for scancode in [0x38u8, 0x39, 0xB9, 0xB8, 0x23, 0xA3] {
            if let Some(ev) = ps2.feed_scancode(scancode) {
                assert!(gated.apply(ev, screen));
            }
        }

        let desktop = gated.active_desktop().expect("active desktop");
        assert_eq!(desktop.search_visibility(), SearchVisibility::Open);
        assert_eq!(desktop.nav_focus(), NavFocus::Typing);
        assert_eq!(desktop.search_query(), "h");
        assert_eq!(
            desktop.visual().theme(),
            ThemeMode::Light,
            "typing 'h' in Intent Search must type 'h' and never toggle theme"
        );
    }
}
